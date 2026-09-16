#ifndef TASK_CORES_H
#define TASK_CORES_H

/* Deterministic ESP32-S3 application task placement.
 *
 * Core 0: Wi-Fi/FTM, UDP coordination, control, discovery, OTA, TinyUSB.
 * Core 1: camera server, synchronized capture, UVC frames, native-Y8 capture
 * and centroid detection. The esp32-camera copy task uses the workload hook
 * in camera_capture.c: QVGA raw and JPEG on core1; larger raw on core0.
 * Driver buffers and the separate bounded UDP sender overlap acquisition,
 * processing and transport without retaining an unbounded frame backlog. */
#define FTMCS_CONTROL_CORE 0
#define FTMCS_CAMERA_CORE  1

#endif /* TASK_CORES_H */
