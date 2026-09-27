/*
 * cmd_server.c -- see cmd_server.h.
 *
 * A TCP command server that mirrors the UART console over the network.
 * Listens on CONFIG_FTMCS_CMD_PORT (8081), reads lines, dispatches them
 * through esp_console_run(), and streams the output back to the client.
 *
 * Output redirection: ESP-IDF's newlib doesn't provide dup/dup2, so we
 * register a socket VFS and assign a private FILE to this task's stdout.
 * Never freopen the shared UART FILE: other tasks may be logging through it.
 */
#include <stdatomic.h>
#include "cmd_server.h"
#include "recovery.h"

#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <errno.h>
#include <sys/fcntl.h>

#include "esp_console.h"
#include "esp_err.h"
#include "esp_log.h"
#include "esp_vfs.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "lwip/sockets.h"
#include "task_cores.h"

static const char *TAG = "cmd_server";

#define CMD_BUF_LEN    768
#define BACKLOG        4
#define CLIENT_IDLE_TIMEOUT_MS 1000
static atomic_bool s_client_active;
#define VFS_PREFIX     "/cmdsock"

/* The current client socket, used by the VFS write hook. -1 = not redirecting. */
static int s_redirect_sock = -1;

static _Atomic bool s_running = false;
static _Atomic int s_service_state;

/* ---- minimal VFS that writes to the current client socket ---- */
static ssize_t vfs_write_p(void *p, int fd, const void *data, size_t size)
{
    (void)p; (void)fd;
    if (s_redirect_sock < 0) return size;
    int sent = 0;
    const char *buf = data;
    while ((size_t)sent < size) {
        int n = send(s_redirect_sock, buf + sent, size - sent, 0);
        if (n <= 0) break;
        sent += n;
    }
    return sent;
}
static int vfs_fsync_p(void *p, int fd)
{
    (void)p; (void)fd;
    return 0;
}
static int vfs_open_p(void *p, const char *path, int flags, int mode)
{
    (void)p; (void)path; (void)flags; (void)mode;
    return 1;  /* fake FD so freopen succeeds */
}
static int vfs_close_p(void *p, int fd)
{
    (void)p; (void)fd;
    return 0;
}

static esp_vfs_t s_cmd_vfs = {
    .flags = ESP_VFS_FLAG_CONTEXT_PTR,
    .write_p = &vfs_write_p,
    .open_p = &vfs_open_p,
    .close_p = &vfs_close_p,
    .fsync_p = &vfs_fsync_p,
};

/* Run one command line, redirecting stdout to the socket. */
static void run_line_to_socket(int sock, char *line)
{
    uint32_t guard=recovery_begin(REC_COMMAND,30000);
    FILE *saved_stdout=stdout;
    /* Swap stdout to our socket-backed VFS. */
    s_redirect_sock = sock;
    FILE *client_stdout=fopen("/cmdsock/1", "w");
    if(!client_stdout) { s_redirect_sock=-1; recovery_end(guard); return; }
    stdout=client_stdout;
    setvbuf(stdout, NULL, _IONBF, 0);

    int ret = 0;
    esp_err_t err = esp_console_run(line, &ret);
    if (err == ESP_ERR_NOT_FOUND) {
        printf("Unrecognized command. Type 'help'.\n");
    } else if (err == ESP_ERR_INVALID_ARG) {
        printf("Console error: invalid arguments or command line too long\n");
    } else if (err != ESP_OK) {
        printf("Console error: %s\n", esp_err_to_name(err));
    } else if (ret != 0) {
        printf("Error: command returned %d\n", ret);
    }
    fflush(stdout);

    /* Restore stdout to the UART console (FD 1, which the UART VFS owns). */
    s_redirect_sock = -1;
    stdout=saved_stdout;
    fclose(client_stdout);
    recovery_end(guard);
}

static void server_task(void *arg)
{
    struct sockaddr_in srv = {0};
    srv.sin_family = AF_INET;
    srv.sin_port = htons(CONFIG_FTMCS_CMD_PORT);
    srv.sin_addr.s_addr = htonl(INADDR_ANY);

    int listen_sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (listen_sock < 0) {
        ESP_LOGE(TAG, "socket() failed");
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }
    int opt = 1;
    if (setsockopt(listen_sock, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt)) != 0) {
        ESP_LOGE(TAG, "listener socket option failed");
        close(listen_sock);
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }
    if (bind(listen_sock, (struct sockaddr *)&srv, sizeof(srv)) != 0) {
        ESP_LOGE(TAG, "bind(%d) failed", CONFIG_FTMCS_CMD_PORT);
        close(listen_sock);
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }
    if (listen(listen_sock, BACKLOG) != 0) {
        ESP_LOGE(TAG, "listen() failed");
        close(listen_sock);
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }
    /* READY means the listener and command output routing both exist. */
    if (esp_vfs_register(VFS_PREFIX, &s_cmd_vfs, &s_cmd_vfs) != ESP_OK) {
        ESP_LOGE(TAG, "command VFS registration failed");
        close(listen_sock);
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }
    s_service_state = SERVICE_READY;
    ESP_LOGI(TAG, "command TCP server listening on port %d", CONFIG_FTMCS_CMD_PORT);

    while (s_running) {
        struct sockaddr_in cli;
        socklen_t clen = sizeof(cli);
        int csock = accept(listen_sock, (struct sockaddr *)&cli, &clen);
        if (csock < 0) {
            if (s_running) ESP_LOGW(TAG, "accept() failed");
            continue;
        }
        atomic_store(&s_client_active, true);
        /* A connect-only probe or abandoned browser request must not occupy
         * the node's deliberately single-command stdout redirect for five
         * seconds. Real clients write their one-line command immediately;
         * retire an idle client after one second and retain a small accept
         * backlog so control reconnects survive transient discovery races. */
        struct timeval recv_tv = {
            .tv_sec = CLIENT_IDLE_TIMEOUT_MS / 1000,
            .tv_usec = (CLIENT_IDLE_TIMEOUT_MS % 1000) * 1000,
        };
        struct timeval send_tv = { .tv_sec = 5, .tv_usec = 0 };
        setsockopt(csock, SOL_SOCKET, SO_RCVTIMEO, &recv_tv, sizeof(recv_tv));
        setsockopt(csock, SOL_SOCKET, SO_SNDTIMEO, &send_tv, sizeof(send_tv));

        send(csock, "ftmcs> ", 7, 0);

        char buf[CMD_BUF_LEN];
        int pos = 0;
        while (s_running) {
            char c;
            int n = recv(csock, &c, 1, 0);
            if (n <= 0) break;
            if (c == '\r') continue;
            if (c == '\n') {
                buf[pos] = '\0';
                if (pos > 0) {
                    run_line_to_socket(csock, buf);
                }
                send(csock, "ftmcs> ", 7, 0);
                pos = 0;
            } else if (pos < CMD_BUF_LEN - 1) {
                buf[pos++] = c;
            }
        }
        close(csock);
        atomic_store(&s_client_active, false);
    }
    esp_vfs_unregister(VFS_PREFIX);
    close(listen_sock);
    s_running = false;

    s_service_state = SERVICE_STOPPED;
    vTaskDelete(NULL);
}

bool cmd_server_start(void)
{
    int expected = SERVICE_STOPPED;
    if (!atomic_compare_exchange_strong(&s_service_state, &expected, SERVICE_STARTING)) return true;
    s_running = true;
    /* Keep control responsive when the camera producer/decoder saturate core
     * 1 at high frame rates. Wi-Fi's core-0 tasks run at much higher
     * priorities, so this low-priority command task remains cooperative. */
    BaseType_t ok = xTaskCreatePinnedToCore(server_task, "cmd_srv", 6144,
                                            NULL, 4, NULL,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create cmd server task");
        s_running = false;

        s_service_state = SERVICE_STOPPED;
        return false;
    }
    return true;
}

void cmd_server_stop(void)
{
    s_running = false;
    /* The accept() will return when the socket closes on stop. We just wait. */
    for (int i = 0; i < 20 && s_service_state != SERVICE_STOPPED; i++) {
        vTaskDelay(pdMS_TO_TICKS(50));
    }
}

bool cmd_server_running(void) { return s_running; }
bool cmd_server_client_active(void) { return atomic_load(&s_client_active); }
service_state_t cmd_server_state(void) { return (service_state_t)s_service_state; }
