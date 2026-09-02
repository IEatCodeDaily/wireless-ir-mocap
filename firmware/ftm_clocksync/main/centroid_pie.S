#include "sdkconfig.h"
#include "soc/soc_caps.h"

/* ESP32-S3 PIE/SIMD leading-dark-block scanner.
 *
 * Returns the byte offset after complete leading 16-byte blocks for which every
 * unsigned pixel is strictly below threshold. The first mixed/bright block is
 * rewound and handled by the existing exact packed/scalar detector. Camera
 * rows are 16-byte aligned; generic callers retain the C fallback.
 */
#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
    .text
    .align 4
    .global centroid_pie_skip_dark16
    .type centroid_pie_skip_dark16, @function
centroid_pie_skip_dark16:
    entry sp, 32
    mov   a8, a2
    srli  a9, a3, 4
    beqz  a9, .Lzero

    /* Context: 16 bytes of 0x80, followed by 16 bytes threshold^0x80. */
    ee.vld.128.ip q0, a4, 16
    ee.vld.128.ip q1, a4, 16
.Lloop:
    ee.vld.128.ip q2, a2, 16
    ee.zero.accx
    ee.xorq q2, q2, q0
    ee.vcmp.lt.s8 q3, q2, q1
    ee.vmulas.s8.accx q3, q3
    /* ESP32-S3 PIE needs two independent cycles before ACCX is readable. */
    nop
    nop
    rur.ACCX_0 a7
    bnei  a7, 16, .Lmixed
    addi  a9, a9, -1
    bnez  a9, .Lloop
    sub   a2, a2, a8
    retw.n
.Lmixed:
    addi  a2, a2, -16
    sub   a2, a2, a8
    retw.n
.Lzero:
    movi  a2, 0
    retw.n
    .size centroid_pie_skip_dark16, .-centroid_pie_skip_dark16
#endif
