// =============================================================================
//  OPad V4 enclosure: shared parameters
//  Included by opad_enclosure.scad and tools/fit_check.scad.
//
//  For the V3 boards (hardware/pcb/V3): the carrier, the USB board on an 8-way FFC,
//  and the three-key MX / HE modules on one 14-way FFC.
//  V4 is the V3 case inside a new faceted exterior ("Stealth", at the end of this
//  file); everything inside is V3's. V3 was built on V1.1 (hardware/3d/custom_case/V1.1 at commit aaabc1a);
//  what V3 changed is marked "V3:".
//
//  World frame: origin at the front-left bottom corner of the bottom plate,
//  X to the right, Y toward the screen (rear), Z up. The top case sits on the
//  bottom plate's base, so its underside is at z = BASE_T.
//
//  Deck frame (at_deck): origin at the centre of the screen glass, on the deck
//  surface. x = case X, y ("a") up the slope, z along the deck normal, so a
//  point D mm behind the glass front is at z = -D.
// =============================================================================

$fn = 64;

// --- Outline -----------------------------------------------------------------
// V3: 84 mm wide (V1.1: 76) for the 71.05 mm module, and for the USB board in the
// rear-right corner beside the screen stack
CASE_W      = 84.0;
WALL        = 2.4;    // 3 perimeters at 0.4 mm (design-guide minimum)
CORNER_R    = 4.5;
BASE_T      = 2.0;    // bottom plate floor
TOL         = 0.20;   // FDM fit clearance

// --- Key deck (MX / HE input module V3) --------------------------------------
MX_CUT          = 14.0;
PLATE_T         = 1.5;
MX_PITCH        = 19.05;
KEY_Y           = 16.5;
KEY_X           = [for (i = [-1 : 1]) CASE_W/2 + i * MX_PITCH];   // V3: three keys
KEY_TOP_T       = 3.8;    // deck skin away from the 16 x 16 switch reliefs
MX_PLATE_TO_PCB = 5.0;
MODULE_PCB_T    = 1.6;
MODULE_BELOW    = 1.85;   // Kailh socket under the MX module
MODULE_J1_BELOW = 2.5;    // V3: FFC connector J1 (JUSHUO AFA07, 2.5 mm), the lowest part of either module
// Module frame -> world: KiCad X, Y of hardware/pcb/V3/{MX,HE} (keys at Y 83.5,
// middle key at X 147.525, rear edge Y 69)
function mod_to_world(p) = [CASE_W/2 + (p[0] - 147.525), KEY_Y + (83.5 - p[1])];
MODULE_HOLES    = [for (p = [[115.5, 72.5], [179.55, 72.5], [115.5, 89.5], [179.55, 89.5]]) mod_to_world(p)];
MODULE_OUTLINE  = [CASE_W/2 - 35.525, 7, CASE_W/2 + 35.525, 31];   // x0, y0, x1, y1 (71.05 x 24)
// J1 body: 21.06 x 5.3 mm at the rear edge, centred on the middle key, mouth 0.3 mm inside the edge
MODULE_J1       = [CASE_W/2 - 10.6, 31 - 0.3 - 5.0, CASE_W/2 + 10.6, 31 + 0.2];
J1_SLOT_Z       = 1.25;   // cable entry below the module PCB

// Screwless module mount: pins on bosses under the key deck locate the module through
// its four corner holes (V3: four, decision H16), so it stays put while the case is
// upside down for assembly; posts on the bottom plate take the pin tips in holes and
// clamp it up against the bosses.
MODULE_FLOOR_CLR = 0.5;   // J1, the lowest part of either module, above the floor
MODULE_PIN_D     = 1.9;   // in the 2.2 mm NPTH holes
MODULE_PIN_INTO  = 1.5;   // pin length past the module, into the post
MODULE_PIN_HOLE  = MODULE_PIN_D + 0.4;   // hole in the post
// Ribs on the bottom plate under the MX sockets, so a switch pushed into its socket
// does not bend the module; they clear every HE part by 0.5 mm or more
SOCKET_RIB_GAP   = 0.1;   // rib top to socket bottom
MODULE_PCB_BOT   = BASE_T + MODULE_J1_BELOW + MODULE_FLOOR_CLR;
MODULE_PCB_TOP  = MODULE_PCB_BOT + MODULE_PCB_T;
KEY_DECK_H      = MODULE_PCB_TOP + MX_PLATE_TO_PCB;         // world z of the plate top

// --- Screen pod ----------------------------------------------------------------
TILT        = 16;     // deck angle
Y_KEY_END   = 32;     // key deck ends, screen pod begins
POD_Y0      = 35;     // front edge of the pod's top face
POD_TOP_T   = 3.0;    // pod skin (the glass ledge is POD_TOP_T - POCKET_D thick)

// Waveshare ESP32-S3-Touch-LCD-2, from the 2024-11-08 drawing and STEP model
GLASS_X     = 59.22;  // the STEP glass is larger than the drawing's 58.8 x 37.1
GLASS_Y     = 37.52;
GLASS_T     = 1.10;
GLASS_R     = 2.60;
POCKET_CLR  = 0.30;
TAPE_T      = 0.15;   // double-sided tape under the glass edge
POCKET_X    = GLASS_X + 2*POCKET_CLR;
POCKET_Y    = GLASS_Y + 2*POCKET_CLR;
POCKET_R    = GLASS_R + POCKET_CLR;
POCKET_D    = GLASS_T + TAPE_T;          // glass front ends flush with the frame
BORDER      = 3.5;                       // frame between pocket and pod edge
FRAME_A     = POCKET_Y/2 + BORDER;       // half extent of the pod face along the slope

// As V1.1: the glass sits in a pocket, taped on the ledge round the opening, its front
// flush with the frame; the pocket's walls hold it sideways. The stack drops in from
// the top through the opening.
WS_PCB_XC   = 0.21;   // Waveshare PCB centre relative to the glass centre (deck x)
WS_PCB_X    = 48.22;
WS_PCB_Y    = 35.02;
WS_BACK     = 7.2;    // glass front -> Waveshare PCB back
HDR_PLASTIC = 2.5;    // male header plastic on the Waveshare
THROUGH_X   = 48.8;   // opening the Waveshare and carrier pass through (as V1.1)...
THROUGH_Y   = 35.6;
WS_USB_X    = 25.5;   // the Waveshare's own USB-C face (deck x): V3 covers it, the case has no opening there
WS_USB_A    = 4.79;   // ...widened round that USB-C (a = -4.79..4.79), which stands out past the PCB
WS_HOLES    = [[21.31, 14.5], [21.31, -14.5], [-20.89, 14.5], [-20.89, -14.5]];

// Controller carrier V3 (hardware/pcb/V3/Carrier) on 8.5 mm sockets.
// Carrier KiCad frame -> deck: x = CARRIER_EDGE_X + (Y - 100), a = X - 117.5
SOCKET_H    = 8.5;
CARRIER_TOP = WS_BACK + HDR_PLASTIC + SOCKET_H;   // 19.5
CARRIER_T   = 1.6;
CARRIER_BOT = CARRIER_TOP + CARRIER_T;            // 19.8
CARRIER_EDGE_X = WS_PCB_XC - 24.1;                // non-USB end (deck x)
function car_to_deck(p) = [CARRIER_EDGE_X + (p[1] - 100), p[0] - 117.5];
TAIL        = 1.0;    // socket pin tails, clipped
ROW_A       = 15.24;  // socket rows
CARRIER_A   = 17.5;
CARRIER_END_X = car_to_deck([0, 148.2])[0];       // USB end (deck x)
// The carrier is a frame: rear rail a 10.5..17.5, front rail a -17.5..-12.3, solid at the
// non-USB end; the window is open at the USB end except for the lug J_USB sits on
CARRIER_WIN = [car_to_deck([0, 115])[0], -12.3, 10.5];      // window: from x, a0, a1
CARRIER_LUG = [car_to_deck([0, 141.2])[0], -3.1, 10.5];     // lug: from x to the end, a0, a1
POST_GAP    = 0.5;    // bottom-plate posts stop this far under the carrier

// V3: USB connector J_USB (8-way FFC, 2.5 mm tall) on the carrier TOP, on the lug,
// mouth towards the USB end
JUSB_MOUTH_X = car_to_deck([0, 147.9])[0];         // 0.3 mm inside the end
JUSB_A      = 122.2 - 117.5;                       // contact row centre
FFC8_W      = 9.0;    // 8-way, 1.0 mm FFC: (8 + 1) x 1.0 mm wide
FFC_STIFF   = 2.0;    // stiffened cable end left outside a connector's mouth: it cannot bend

// V3: module connector J_MOD (FFC, 2.5 mm tall) on the carrier TOP at the non-USB end,
// cable leaving towards the left wall between the carrier and the Waveshare
JMOD        = car_to_deck([117.5, 104.9]);         // contact row centre
JMOD_H      = 2.5;
FFC_W       = 15.0;   // 14-way, 1.0 mm FFC: (14 + 1) x 1.0 mm wide
FFC_T       = 0.6;    // 0.3 mm cable, 0.6 mm allowed (stiffeners, waviness)

// V3: 1.4 mm (V1.1: 0.6) so the FFC can pass under the front of the stack
FLOOR_CLR   = 1.4;    // lowest stack point above the floor

// Lowest point of the stack decides how high the screen sits
function _low(a, d) = a * sin(TILT) - d * cos(TILT);
DZ_LOW  = min(_low(-(ROW_A + 0.9), CARRIER_BOT + TAIL),
              _low(-CARRIER_A, CARRIER_BOT));
Z_C     = BASE_T + FLOOR_CLR - DZ_LOW;           // glass centre height
Y_C     = POD_Y0 + FRAME_A * cos(TILT);          // glass centre Y
H_REAR  = Z_C + FRAME_A * sin(TILT);             // highest point of the case

// Rear: the wall has to clear the carrier's rear-bottom edge
_RC_Y   = Y_C + CARRIER_A * cos(TILT) + CARRIER_BOT * sin(TILT);
_RC_Z   = Z_C + CARRIER_A * sin(TILT) - CARRIER_BOT * cos(TILT);
CASE_L  = ceil((_RC_Y + 0.8 + WALL) * 2) / 2;
Z_KNEE  = _RC_Z + 1.0;   // rear wall is vertical up to here, then leans with the deck

// V3: USB board (hardware/pcb/V3/USB, 20 x 22 mm) flat on the floor in the rear-right
// corner, jack through the rear wall. KiCad frame -> world: x = USB_X0 + (X - 100),
// y = USB_REAR - (Y - 100); the jack's mouth is on its Y = 100 edge, J2 on the Y = 122 edge
USB_BW      = 20.0;
USB_BL      = 22.0;
USB_T       = 1.6;
USB_STANDOFF = 1.5;   // board bottom above the floor: the jack's shell legs stand 1.0 mm out under it, and J2 clears the lug
USB_BOT     = BASE_T + USB_STANDOFF;
USB_TOP     = USB_BOT + USB_T;
USB_X0      = CASE_W - WALL - 2*TOL - USB_BW;      // right edge 0.4 from the right wall: its rounded corner clears the case's
USB_REAR    = CASE_L - WALL - TOL - 0.4;           // rear edge; the jack's shell stands 0.4 mm past it
USB_FRONT   = USB_REAR - USB_BL;
USB_XC      = USB_X0 + USB_BW/2;                   // the jack and J2 are on the board's centre line
function usb_to_world(p) = [USB_X0 + (p[0] - 100), USB_REAR - (p[1] - 100)];
USB_HOLES   = [for (p = [[102.5, 103.0], [117.5, 103.0]]) usb_to_world(p)];
USB_PIN_D   = 1.9;    // in the board's 2.2 mm holes (pins on the top case's blocks)
USB_PIN_INTO = 1.0;   // pin length past the board, into the post
USB_PIN_HOLE = USB_PIN_D + 0.4;   // hole in the post
USB_JACK_W  = 8.94;   // HRO TYPE-C-31-M-12
USB_JACK_H  = 3.26;
USB_JACK_L  = 7.75;   // from the mouth (0.4 mm past the edge) back over the board
USB_AXIS_Z  = USB_TOP + USB_JACK_H/2;
USB_OPEN_D  = 7.3;    // rear-wall opening: a stadium for a 12 x 6.5 mm plug overmold
USB_CLAMP   = 0.0;    // top-case blocks on the board's rear corners, this far above its top
J2_ENTRY_Z  = USB_TOP + 1.25;                      // cable entry into J2 above the board

// --- Snap fit ----------------------------------------------------------------
SNAP_BEAD_H = 0.35;
SNAP_BEAD_L = 14.0;
SNAP_Z      = 2.6;    // above the top case's underside
SNAP_SIDE_Y = [CASE_L * 0.3, CASE_L * 0.7];   // left wall
SNAP_RIGHT_Y = [CASE_L * 0.3, 45.0];           // V3: right wall, in front of the USB board
SNAP_END_X  = [CASE_W * 0.3, CASE_W * 0.7];   // front wall
SNAP_REAR_X = [19.0, 51.0];                    // V3: rear wall, either side of the pry notch, left of the USB board
NOTCH_X     = 35.0;                            // V3: rear pry notch centre (V1.1: the middle)
RIM_H       = 4.6;
RIM_T       = 1.6;

// --- Feet ----------------------------------------------------------------------
FOOT_D      = 12.7;   // soft silicone bumpers, 12.7 mm (1/2")
FOOT_REC    = 0.6;    // locating recess depth
FOOT_POS    = [[10.5, 10.5], [CASE_W - 10.5, 10.5], [10.5, CASE_L - 10.5], [CASE_W - 10.5, CASE_L - 10.5]];

module at_deck() translate([CASE_W/2, Y_C, Z_C]) rotate([TILT, 0, 0]) children();
function deck_to_world(p) = [CASE_W/2 + p[0],
                             Y_C + p[1]*cos(TILT) - p[2]*sin(TILT),
                             Z_C + p[1]*sin(TILT) + p[2]*cos(TILT)];

// --- The module cable (FFC), as a ribbon through these points (world) ----------
// From J_MOD out of the carrier's left end, down past the stack, across the floor to the
// middle, one 45 deg fold, then straight forward into the module's J1. The cable's width
// lies along the first segment's normal until the fold; see tools/reference_models.scad.
FFC_FLOOR_Z = BASE_T + 0.35;
JMOD_EXIT   = deck_to_world([CARRIER_EDGE_X - 1.5, JMOD[1], -(CARRIER_TOP - 1.2)]);
FFC_DROP_X  = CASE_W/2 + CARRIER_EDGE_X - 4.5;     // where it turns down, left of the carrier
FFC_FOLD    = [CASE_W/2, JMOD_EXIT[1]];            // the 45 deg fold, under the carrier's window
J1_ENTRY    = [CASE_W/2, 31 + 0.2, MODULE_PCB_BOT - J1_SLOT_Z];
FFC_RUN_Y   = Y_C + (CARRIER_TOP - 1.2) * sin(TILT);   // centre line of the run across the floor (world y)

// No cable channels: both cables lie loose on the floor.

// --- The USB cable (8-way FFC) ------------------------------------------------------
// Out of J_USB towards the USB end, past the stiffened end one 45 deg fold, then forward
// in the free space right of the stack, down in front of the USB board, back along the
// floor and up into J2 at the board's front edge
USB_RUN_D   = CARRIER_TOP - 1.2;                       // cable depth beside the stack (as J_MOD's)
USB_FOLD_X  = JUSB_MOUTH_X + FFC_STIFF + FFC8_W/2;      // deck x of the run after the fold
USB_DROP_Y  = 41.5;                                     // world y where it turns down to the floor
USB_DROP_A  = (USB_DROP_Y - Y_C - USB_RUN_D * sin(TILT)) / cos(TILT);
USB_FLOOR_Y = 52.5;                                     // where it leaves the floor to rise into J2

// --- V4 exterior ("Stealth") -----------------------------------------------------
// The outside is a top line (side profile) swept across the width with a faceted
// section, cut to a plan with the front corners cut off. The screen face (the glass
// pocket and its frame) and the key deck are V3's; the inside is V3's cavity, kept
// WALL inside the new outside everywhere.
Y_POD_F     = Y_C - FRAME_A * cos(TILT);   // the screen face's front edge (= POD_Y0)
Z_POD_F     = Z_C - FRAME_A * sin(TILT);
Y_POD_R     = Y_C + FRAME_A * cos(TILT);   // ...and its rear edge
// Top line (y, z), front to rear: a 2.5 mm chamfer at the front, the flat key deck, a
// three-plane rise to the screen face, the face, and two planes down the back
TOP_LINE    = [[0, KEY_DECK_H - 2.5], [2.5, KEY_DECK_H], [25, KEY_DECK_H],
               [29.5, KEY_DECK_H + 1.8], [33, KEY_DECK_H + 5.5], [Y_POD_F, Z_POD_F],
               [Y_POD_R, H_REAR], [CASE_L - 3, H_REAR - 3], [CASE_L, Z_KNEE + 3]];
// Side facets, from the side wall to the top: [inwards, below the top line]. A steep
// one, then a shallow one; a V-groove runs along the crease between them. The steep one
// starts 4 mm under the key deck: any deeper and the wall that follows it inside comes
// down onto the bottom plate's rim (the 6 mm of the concept models did)
SIDE_FACETS = [[0, -4], [2, -1.8], [8, 0]];
CREASE_V    = 0.8;    // groove: a 0.8 mm square on its corner, 0.57 mm deep
FRONT_CUT   = [6, 12];   // front corners cut off: 6 mm along the front, 12 mm along the sides

echo(str("V3: USB board x ", USB_X0, "..", USB_X0 + USB_BW, ", y ", USB_FRONT, "..", USB_REAR,
         ", jack axis z ", USB_AXIS_Z));
echo(str("V3: case ", CASE_W, " x ", CASE_L, " mm, key deck ", KEY_DECK_H, " mm, rear ", H_REAR,
         " mm, glass centre (Y ", Y_C, ", Z ", Z_C, ")"));
