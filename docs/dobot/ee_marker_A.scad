// Dobot end-effector LED marker "A" (wide, 4 LEDs) - built FROM the universal
// marker plate: its mount block and its LED tube are imported unchanged, so the
// fit on the arm and the LED seat are exactly the old part's.
//
// Tool frame (mm): origin = socket axis at the socket front face, +Y into the
// socket (toward wrist), +Z up.  Same frame as universal_marker_plate_leds.json.
//
// Measured from universal_marker_plate.stl:
//   mount block  x -12.55..12.55, y -1.70..21.00, z -18.17..-7.17 (+ screw counterbore)
//   plate        z -18.17..-13.17 (5 mm); LED tube OD 13, bore 5.2 (6.0 mouth), top z 0.83
//   (tube = old profile revolved WITHOUT its side slot: leads exit straight down)
//
// Layout: docs/dobot/ee_layout.py, constrained to y <= 45 (clear of the wrist)
// and >= 35 mm from the mount: min LED spacing 123 mm, any one LED hidden still
// labels uniquely (margin 30 mm vs 16 mm needed).
// Needs universal_marker_plate.stl next to this file.
$fn = 48;
PLATE = "universal_marker_plate.stl";

POST_H = 30;                                   // raised LEDs sit this much higher
LEDS = [[  94, -126, 0],                       // L1 low
        [ -66, -114, 0],                       // L2 low
        [-134,   -7, POST_H],                  // L3 raised
        [  93,   -7, POST_H]];                 // L4 raised

MOUNT_C = [0, 10];                             // centre of the old mount block

Z_BOT = -18.17; Z_TOP = -13.17;                // old plate bottom/top
// C channel, open DOWNWARD: cable runs underneath from the mount to every LED
ch_w = 14;                                     // arm width
ch_h = Z_TOP - Z_BOT;                          // 5 mm, same as the old plate
roof = 2.0;                                    // material left above the slot
cable_w = 6;                                   // slot width, 2-4 thin wires

module mount_block() {                         // the old mount, cut out of the old plate
    intersection() {
        import(PLATE);
        translate([-14.5, -2.5, Z_BOT - 1]) cube([29, 24, 12]);
    }
}
module led_tube() {                            // the old tube's profile (measured), revolved: no side slot,
    rotate_extrude($fn = 64) polygon([          // leads go straight down the 5.2 mm bore instead
        [2.6, Z_TOP - 0.5], [9.0, Z_TOP - 0.5],     // sunk 0.5 mm into the pad so it fuses
        [9.0, Z_TOP], [7.3, Z_TOP + 0.77], [6.74, Z_TOP + 1.57], [6.5, Z_TOP + 1.92],   // fillet starts flush with the r 9 pad: no overhang
        [6.5, 0.83], [3.0, 0.83],               // top rim, 6.0 mm mouth
        [3.0, 0.03], [2.6, 0.03]]);             // flange seat step, 5.2 mm bore below
}
module along(q, from) {                        // place children along MOUNT_C -> q, starting at `from`
    a = atan2(q[1] - MOUNT_C[1], q[0] - MOUNT_C[0]);
    translate([MOUNT_C[0], MOUNT_C[1], 0]) rotate([0, 0, a]) translate([from, 0, 0]) children();
}
function len_to(q) = norm([q[0] - MOUNT_C[0], q[1] - MOUNT_C[1]]);

module arm(q)      along(q, 0)  translate([0, -ch_w / 2, Z_BOT]) cube([len_to(q), ch_w, ch_h]);
module arm_slot(q) along(q, 13) translate([0, -cable_w / 2, Z_BOT - 1]) cube([len_to(q) - 13, cable_w, ch_h - roof + 1]);

module led_site(L) {                           // pad + riser (raised LEDs) + old tube on top
    translate([L[0], L[1], 0]) {
        translate([0, 0, Z_BOT]) cylinder(r = 9, h = ch_h + L[2]);
        translate([0, 0, L[2]]) led_tube();
    }
}
module led_hole(L)                             // straight hole: bore down through riser + floor
    translate([L[0], L[1], Z_BOT - 1]) cylinder(d = 5.2, h = ch_h + L[2] + 2);

module marker() {
    difference() {
        union() for (L = LEDS) { arm(L); led_site(L); }
        for (L = LEDS) { arm_slot(L); led_hole(L); }
        // the mount footprint is replaced wholesale by the old block below
        translate([-12.55, -1.70, Z_BOT - 1]) cube([25.1, 22.7, 30]);
    }
    mount_block();                             // added last: identical to the old plate by construction
}
marker();
