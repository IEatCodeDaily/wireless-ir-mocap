#ifndef OTA_SERVER_H
#define OTA_SERVER_H

#include <stdbool.h>

/* Start the authenticated HTTP firmware upload endpoint on /ota. */
bool ota_server_start(void);
bool ota_server_uploading(void);

/* Supervisor-only: caller must recheck its continuous IP/service-ready window.
 * True only when already valid or the mark-valid operation succeeds. */
bool ota_try_mark_running_app_valid(void);

#endif /* OTA_SERVER_H */
