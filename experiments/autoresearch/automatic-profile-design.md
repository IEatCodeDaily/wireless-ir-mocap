# Automatic profile promotion (pending qualification)

The tested raw-ring override is volatile and defaults to 32 KiB. Do not describe the 64 KiB result as a deployed default. After repeated/shared-node qualification, introduce explicit `auto` (numeric 0) and retain 32/48/64 overrides for controls.

The vendor hook must receive the requested camera width and height from `cam_obj_t` at DMA sizing. Do not consult the previous camera resolution global during reinitialization. Initially select only exact qualified dimensions (e.g. 640x480), with 32 KiB fallback for everything else. Preserve current chunk rounding and leave JPEG/direct DMA untouched. Report both requested and effective ring values.

Gate promotion on OFF/start cycles across QVGA/VGA/HD/SXGA/FHD, raw pattern integrity, retained manual overrides, bounded allocation failure, and all reachable nodes. Clock changes are a separate factor and must not be silently bundled into a ring-only comparison. External timing remains pending while the analyzer is unavailable.
