# Top-level CMakeLists for the FTM clock-sync firmware.
# This project builds for ESP32-S3 under ESP-IDF v5.3.
#
# One project, two runtime roles (HUB, NODE) selected at compile time via
# sdkconfig.hub / sdkconfig.node. See tools/build_flash.bat.
cmake_minimum_required(VERSION 3.16)

# Boilerplate pulled in *before* the project() call so sdkconfig is honoured.
include($ENV{IDF_PATH}/tools/cmake/project.cmake)

project(ftm_clocksync)
