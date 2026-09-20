cmake_minimum_required(VERSION 3.16)

# Reuse the tracker's vendored usb_device_uvc (patched for composite CDC+UVC)
# rather than pulling a second copy: one component, one place to patch.
set(EXTRA_COMPONENT_DIRS "${CMAKE_CURRENT_LIST_DIR}/../ftm_clocksync/components")

include($ENV{IDF_PATH}/tools/cmake/project.cmake)

# That vendored component calls tud_video_n_streaming_reset_deferred(), which
# only exists in the tracker's PATCHED TinyUSB. managed_components/ is
# regenerated from the lockfile on a clean checkout, so the patch has to be
# re-applied by the build or the first clean build fails with a confusing
# "implicit declaration" deep inside a dependency.
set(_tinyusb_video
    "${CMAKE_CURRENT_LIST_DIR}/managed_components/espressif__tinyusb/src/class/video/video_device.h")
set(_uvc_patch
    "${CMAKE_CURRENT_LIST_DIR}/../ftm_clocksync/patches/tinyusb-uvc-recovery.patch")

if(EXISTS "${_tinyusb_video}")
    file(READ "${_tinyusb_video}" _tinyusb_video_src)
    string(FIND "${_tinyusb_video_src}" "tud_video_n_streaming_reset_deferred" _patched)
    if(_patched EQUAL -1)
        message(STATUS "camtest: applying tinyusb-uvc-recovery.patch")
        execute_process(
            COMMAND git apply --directory=firmware/camtest "${_uvc_patch}"
            WORKING_DIRECTORY "${CMAKE_CURRENT_LIST_DIR}/../.."
            RESULT_VARIABLE _patch_rc)
        if(NOT _patch_rc EQUAL 0)
            message(FATAL_ERROR
                "camtest: failed to apply ${_uvc_patch}. Apply it by hand:\n"
                "  git apply --directory=firmware/camtest ${_uvc_patch}")
        endif()
    endif()
endif()

project(camtest)
