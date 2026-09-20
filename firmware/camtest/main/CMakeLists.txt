idf_component_register(
    SRCS "app_main.c" "cam.c" "cam_console.c" "uvc.c" "usb_cdc_console.c"
    INCLUDE_DIRS "."
    REQUIRES esp32-camera usb_device_uvc console nvs_flash driver esp_timer
             esp_vfs_console
)
