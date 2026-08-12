/*
 * ftm_sync.h -- Wi-Fi FTM session orchestration (runtime role dispatch).
 *
 *   master (node_id 0): the SoftAP is already an FTM responder. This module
 *          runs the master loop (responder offset + idle, clock reference).
 *   initiator (node_id != 0): repeatedly initiates an FTM session against the
 *          master's SoftAP BSSID (learned via mesh_link), receives the report,
 *          fits the affine model, emits telemetry.
 *
 * Role is runtime; there is one firmware image for all boards.
 */
#ifndef FTM_SYNC_H
#define FTM_SYNC_H

#ifdef __cplusplus
extern "C" {
#endif

/* Initialise internals (registers the FTM event handler). */
void ftm_sync_init(void);

/* Run the loop appropriate to this node's runtime role. Never returns. */
void ftm_sync_loop(void);

#ifdef __cplusplus
}
#endif
#endif /* FTM_SYNC_H */
