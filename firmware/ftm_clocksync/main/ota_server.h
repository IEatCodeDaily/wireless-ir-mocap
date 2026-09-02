#ifndef OTA_SERVER_H
#define OTA_SERVER_H

#include <stdbool.h>

/* Start the authenticated HTTP firmware upload endpoint on /ota. */
bool ota_server_start(void);
bool ota_server_uploading(void);

/* Mark a pending-verify OTA image valid only after it has remained alive long
 * enough for Wi-Fi, control services, and boot camera mode to settle. */
void ota_schedule_mark_running_app_valid(void);

#endif /* OTA_SERVER_H */
