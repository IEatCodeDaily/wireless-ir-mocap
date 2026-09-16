#ifndef FTMCS_NETWORK_SERVICES_H
#define FTMCS_NETWORK_SERVICES_H
/* Called only by app_main, including its boot-clock warmup; never by callbacks.
 * Starts missing services after usable IP, preserves workers across outages. */
void network_services_poll(void);
#endif
