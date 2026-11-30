#!/usr/bin/env python3
"""What generate_v3.py builds a KiCad project with: a part of the netlist
spec, a board (footprints placed from the library, outline, tracks, vias,
zones, text) and the project file.

The caller sets FP_LIB, REV and DATE. Needs the Python that ships KiCad's
pcbnew module.
"""

import json
import math
import os
import uuid

import pcbnew

V3 = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FP_LIB = os.path.join(V3, "lib", "opad.pretty")
REV = ""
DATE = ""

mm = pcbnew.FromMM


def pt(x, y):
    return pcbnew.VECTOR2I(mm(x), mm(y))


def uid():
    return str(uuid.uuid4())


# -----------------------------------------------------------------------------
# Netlist spec
# -----------------------------------------------------------------------------

class Part:
    def __init__(self, ref, symbol, value, footprint, pins, sch, pcb, side="top", rot=0,
                 lcsc="", mpn="", description=""):
        self.ref = ref
        self.symbol = symbol          # symbol name in lib/opad.kicad_sym
        self.value = value
        self.footprint = footprint    # footprint name in lib/opad.pretty
        self.pins = pins              # {pin/pad number: net name or None (no connect)}
        self.sch = sch                # schematic position (mm, on the 2.54 grid)
        self.pcb = pcb                # board position (mm)
        self.side = side
        self.rot = rot
        self.lcsc = lcsc
        self.mpn = mpn
        self.description = description
        self.uuid = uid()


# -----------------------------------------------------------------------------
# Footprint and board helpers
# -----------------------------------------------------------------------------

class BoardBuilder:
    def __init__(self, project):
        self.project = project
        self.board = pcbnew.BOARD()
        self.nets = {}
        self.fps = {}

    def net(self, name):
        # Root-sheet labels become "/NAME" nets; unconnected symbol pins keep KiCad's own name
        if not name.startswith("unconnected-"):
            name = "/" + name
        if name not in self.nets:
            ni = pcbnew.NETINFO_ITEM(self.board, name)
            self.board.Add(ni)
            self.nets[name] = ni
        return self.nets[name]

    def outline(self, points, radius):
        """Closed Edge.Cuts polygon with every 90 degree corner filleted."""
        n = len(points)
        segs = []
        for i in range(n):
            v = points[i]
            p = points[i - 1]
            q = points[(i + 1) % n]
            d1 = unit(v[0] - p[0], v[1] - p[1])
            d2 = unit(q[0] - v[0], q[1] - v[1])
            t1 = (v[0] - radius * d1[0], v[1] - radius * d1[1])
            t2 = (v[0] + radius * d2[0], v[1] + radius * d2[1])
            c = (t1[0] + radius * d2[0], t1[1] + radius * d2[1])
            m = unit(v[0] - c[0], v[1] - c[1])
            mid = (c[0] + radius * m[0], c[1] + radius * m[1])
            segs.append((t1, mid, t2))
        for i in range(n):
            t1, mid, t2 = segs[i]
            arc = pcbnew.PCB_SHAPE(self.board, pcbnew.SHAPE_T_ARC)
            arc.SetArcGeometry(pt(*t1), pt(*mid), pt(*t2))
            self._edge(arc)
            line = pcbnew.PCB_SHAPE(self.board, pcbnew.SHAPE_T_SEGMENT)
            line.SetStart(pt(*t2))
            line.SetEnd(pt(*segs[(i + 1) % n][0]))
            self._edge(line)

    def _edge(self, shape):
        shape.SetLayer(pcbnew.Edge_Cuts)
        shape.SetWidth(mm(0.1))
        self.board.Add(shape)

    def part(self, part, sheetfile):
        fp = pcbnew.FootprintLoad(FP_LIB, part.footprint)
        fp.SetFPID(pcbnew.LIB_ID("opad", part.footprint))
        self.board.Add(fp)
        fp.SetReference(part.ref)
        fp.SetValue(part.value)
        fp.SetPath(pcbnew.KIID_PATH("/" + part.uuid))
        fp.SetSheetfile(sheetfile)
        fp.SetSheetname("")
        for key, value in (("Description", part.description), ("LCSC", part.lcsc), ("MPN", part.mpn)):
            fp.SetField(key, value)
            fp.GetField(key).SetVisible(False)
        # Reference designators go on the fab layer; the silkscreen only carries hand-placed labels
        fp.Reference().SetLayer(pcbnew.F_Fab)
        fp.SetPosition(pt(*part.pcb))
        if part.side == "bottom":
            fp.Flip(fp.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
        fp.SetOrientationDegrees(part.rot)
        for pad in fp.Pads():
            number = pad.GetNumber()
            if not number:
                continue
            name = part.pins.get(number)
            if name is None and part.symbol.startswith("Conn_") and number.isdigit():
                name = "unconnected-(%s-Pin_%s-Pad%s)" % (part.ref, number, number)
            if name:
                pad.SetNet(self.net(name))
        self.fps[part.ref] = fp
        return fp

    def pad(self, ref, number):
        """Centre of a placed pad in mm, so tracks end exactly on pads after flips/rotations."""
        p = next(p for p in self.fps[ref].Pads() if p.GetNumber() == number).GetPosition()
        return (round(pcbnew.ToMM(p.x), 4), round(pcbnew.ToMM(p.y), 4))

    def hole(self, ref, x, y):
        fp = pcbnew.FootprintLoad(FP_LIB, "MountingHole_2.2mm_M2")
        fp.SetFPID(pcbnew.LIB_ID("opad", "MountingHole_2.2mm_M2"))
        self.board.Add(fp)
        fp.SetPosition(pt(x, y))
        fp.SetReference(ref)
        fp.SetBoardOnly(True)
        fp.SetExcludedFromBOM(True)
        fp.SetExcludedFromPosFiles(True)
        fp.Reference().SetVisible(False)
        return fp

    def track(self, net, points, width, layer):
        for a, b in zip(points, points[1:]):
            t = pcbnew.PCB_TRACK(self.board)
            t.SetStart(pt(*a))
            t.SetEnd(pt(*b))
            t.SetWidth(mm(width))
            t.SetLayer(layer)
            t.SetNet(self.net(net))
            self.board.Add(t)

    def via(self, net, x, y, size=0.6, drill=0.3):
        v = pcbnew.PCB_VIA(self.board)
        v.SetPosition(pt(x, y))
        v.SetWidth(mm(size))
        v.SetDrill(mm(drill))
        v.SetNet(self.net(net))
        self.board.Add(v)

    def zone(self, net, layer, rect, clearance=0.3):
        z = pcbnew.ZONE(self.board)
        z.SetLayer(layer)
        z.SetNet(self.net(net))
        z.SetLocalClearance(mm(clearance))
        z.SetMinThickness(mm(0.25))
        z.SetPadConnection(pcbnew.ZONE_CONNECTION_THERMAL)
        z.SetThermalReliefGap(mm(0.3))
        z.SetThermalReliefSpokeWidth(mm(0.4))
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
        z.SetIsFilled(False)
        ol = z.Outline()
        ol.NewOutline()
        x0, y0, x1, y1 = rect
        for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
            ol.Append(mm(x), mm(y))
        self.board.Add(z)

    def text(self, s, x, y, layer, size=0.8, thickness=0.15, angle=0):
        t = pcbnew.PCB_TEXT(self.board)
        t.SetText(s)
        t.SetPosition(pt(x, y))
        t.SetLayer(layer)
        t.SetTextSize(pcbnew.VECTOR2I(mm(size), mm(size)))
        t.SetTextThickness(mm(thickness))
        t.SetTextAngleDegrees(angle)
        if layer in (pcbnew.B_SilkS, pcbnew.B_Fab):
            t.SetMirrored(True)
        self.board.Add(t)

    def save(self, directory, title, aux_origin):
        ds = self.board.GetDesignSettings()
        for attr, value in DESIGN_RULES.items():
            setattr(ds, attr, mm(value))
        nc = ds.m_NetSettings.GetDefaultNetclass()
        nc.SetClearance(mm(0.2))
        nc.SetTrackWidth(mm(0.25))
        nc.SetViaDiameter(mm(0.6))
        nc.SetViaDrill(mm(0.3))
        ds.SetAuxOrigin(pt(*aux_origin))
        ds.SetGridOrigin(pt(*aux_origin))
        tb = self.board.GetTitleBlock()
        tb.SetTitle(title)
        tb.SetRevision(REV)
        tb.SetDate(DATE)
        tb.SetCompany("OPad")
        filler = pcbnew.ZONE_FILLER(self.board)
        filler.Fill(self.board.Zones())
        path = os.path.join(directory, self.project + ".kicad_pcb")
        self.board.Save(path)
        return path


# JLCPCB / PCBWay standard 2-layer capabilities, with margin (mm)
DESIGN_RULES = {
    "m_MinClearance": 0.15,
    "m_CopperEdgeClearance": 0.3,
    "m_HoleClearance": 0.25,
    "m_HoleToHoleMin": 0.4,          # Kailh MX hot-swap land pattern: 0.44 mm between pin hole and peg hole
    "m_TrackMinWidth": 0.15,
    "m_ViasMinSize": 0.5,
    "m_ViasMinAnnularWidth": 0.13,
    "m_MinThroughDrill": 0.3,
    "m_MinSilkTextHeight": 0.8,
    "m_MinSilkTextThickness": 0.15,
}


def unit(dx, dy):
    length = math.hypot(dx, dy)
    return (dx / length, dy / length)


# -----------------------------------------------------------------------------
# Project files
# -----------------------------------------------------------------------------

def write_project(directory, project):
    pro = {
        "board": {
            "design_settings": {
                "defaults": {
                    "board_outline_line_width": 0.1,
                    "copper_line_width": 0.2,
                    "silk_line_width": 0.12,
                    "silk_text_size_h": 0.8,
                    "silk_text_size_v": 0.8,
                    "silk_text_thickness": 0.15,
                },
                "rules": {
                    # JLCPCB / PCBWay standard 2-layer capabilities, with margin
                    "min_clearance": 0.15,
                    "min_connection": 0.0,
                    "min_copper_edge_clearance": 0.3,
                    "min_hole_clearance": 0.25,
                    "min_hole_to_hole": 0.4,
                    "min_microvia_diameter": 0.2,
                    "min_microvia_drill": 0.1,
                    "min_resolved_spokes": 1,
                    "min_silk_clearance": 0.0,
                    "min_text_height": 0.8,
                    "min_text_thickness": 0.15,
                    "min_through_hole_diameter": 0.3,
                    "min_track_width": 0.15,
                    "min_via_annular_width": 0.13,
                    "min_via_diameter": 0.5,
                    "solder_mask_to_copper_clearance": 0.0,
                    "use_height_for_length_calcs": True,
                },
                "track_widths": [0.0, 0.25, 0.4],
                "via_dimensions": [{"diameter": 0.0, "drill": 0.0}, {"diameter": 0.6, "drill": 0.3}],
            },
        },
        "boards": [],
        "libraries": {"pinned_footprint_libs": [], "pinned_symbol_libs": []},
        "meta": {"filename": project + ".kicad_pro", "version": 3},
        "net_settings": {
            "classes": [{
                "name": "Default",
                "clearance": 0.2,
                "track_width": 0.25,
                "via_diameter": 0.6,
                "via_drill": 0.3,
                "microvia_diameter": 0.3,
                "microvia_drill": 0.1,
                "diff_pair_gap": 0.25,
                "diff_pair_via_gap": 0.25,
                "diff_pair_width": 0.2,
                "line_style": 0,
                "wire_width": 6,
                "bus_width": 12,
                "pcb_color": "rgba(0, 0, 0, 0.000)",
                "schematic_color": "rgba(0, 0, 0, 0.000)",
                "priority": 2147483647,
            }],
            "meta": {"version": 4},
        },
        "pcbnew": {"page_layout_descr_file": ""},
        "schematic": {"page_layout_descr_file": ""},
        "sheets": [["", ""]],
        "text_variables": {},
    }
    with open(os.path.join(directory, project + ".kicad_pro"), "w") as f:
        json.dump(pro, f, indent=2)
    with open(os.path.join(directory, "fp-lib-table"), "w") as f:
        f.write('(fp_lib_table\n\t(version 7)\n\t(lib (name "opad") (type "KiCad") '
                '(uri "${KIPRJMOD}/../lib/opad.pretty") (options "") (descr "OPad project footprints"))\n)\n')
    with open(os.path.join(directory, "sym-lib-table"), "w") as f:
        f.write('(sym_lib_table\n\t(version 7)\n\t(lib (name "opad") (type "KiCad") '
                '(uri "${KIPRJMOD}/../lib/opad.kicad_sym") (options "") (descr "OPad project symbols"))\n)\n')


# -----------------------------------------------------------------------------
# Schematic
# -----------------------------------------------------------------------------

def sexpr_block(text, start):
    depth = 0
    for i in range(start, len(text)):
        if text[i] == "(":
            depth += 1
        elif text[i] == ")":
            depth -= 1
            if depth == 0:
                return text[start:i + 1]
    raise ValueError("unbalanced s-expression")


def prop(name, value, x, y, hide=False, angle=0):
    h = " (hide yes)" if hide else ""
    return ('\t\t(property "%s" "%s" (at %.2f %.2f %d)%s (effects (font (size 1.27 1.27))))\n'
            % (name, value, x, y, angle, h))
