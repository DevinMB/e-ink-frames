#!/usr/bin/env python3
"""Parametric 3D-printable Ornate Filigree Magnetic Frame Generator
Matched to off-the-shelf hardware dimensions:
  - Electronics: Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 w/ Battery (B0FWRJD8HZ)
    (7.3" GDEP073E01 display: 170.2 x 111.2 x 0.91 mm; active 160.0 x 96.0 mm)
  - Magnets: 6 x 12mm x 3mm N52 neodymium discs (B0F4KQZ164)
  - Anti-Slip Pads: 6 x 8.5mm x 2.5mm clear adhesive silicone bumpers (B073W1B3G1)
  - Inserts: 6 x M2.5 brass heat-set inserts (B0D3VHXQH5, OD ~3.5-3.8mm)
  - Screws: 6 x M2.5 x 8mm socket head cap screws (B0B88RFGY9)

Generates 4 watertight, zero-support, slicer-ready STLs in ./stl/ + renders in ./renders/:
  1. filigree_front_bezel.stl            (print FACE-UP, 0.16mm layer height)
  2. photopainter_magnetic_backplate.stl (print BACK-DOWN, 0.20mm layer height)
  3. tabletop_kickstand.stl              (print FLAT on side)
  4. van_magnet_mount_plate.stl          (optional slim magnetic adapter for stock wood frame)
"""

from __future__ import annotations

import math
import pathlib
from dataclasses import dataclass

import manifold3d as m3d
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from mpl_toolkits.mplot3d.art3d import Poly3DCollection
import numpy as np
import shapely.affinity as sa
import shapely.geometry as sg
import shapely.ops as so
import trimesh

OUT_DIR = pathlib.Path(__file__).resolve().parent
STL_DIR = OUT_DIR / "stl"
RENDER_DIR = OUT_DIR / "renders"


@dataclass
class FrameParams:
    # 7.3" Spectra 6 raw display inside Waveshare PhotoPainter (GDEP073E01)
    panel_w: float = 170.2
    panel_h: float = 111.2
    panel_tol: float = 0.9          # +0.45mm/side gentle slip clearance
    active_w: float = 159.4         # 0.3mm overlap/side hides white glass border
    active_h: float = 95.4
    active_offset_y: float = 1.6    # shifts active aperture slightly up from bottom FPC chin

    # Outer ornate filigree frame dimensions (100% flat-bottom, zero-support face-up print)
    border_w: float = 24.5          # lush scrollwork + M2.5 insert boss clearance
    bezel_base_t: float = 5.8       # solid flat slab on build plate (houses 5.0mm M2.5 inserts)
    panel_seat_depth: float = 1.9   # upward-facing glass pocket on backplate (0.91mm glass + 1mm foam)
    filigree_h: float = 2.0         # raised relief height (super crisp at 0.16mm layers)

    # PhotoPainter Magnetic Backplate (flush 208.4 x 144.4mm outer edge, zero-support back-down print)
    back_wall_t: float = 4.4        # solid floor housing 3.2mm magnet pockets
    back_cavity_h: float = 12.5     # spacious depth for PhotoPainter PCB + 1500mAh LiPo + foam

    # Magnets: B0F4KQZ164 (12mm x 3mm N52 discs)
    mag_dia: float = 12.35          # +0.35mm press/glue fit
    mag_depth: float = 3.2          # flush for 3mm magnet

    # Silicone Anti-Slip Bumpers: B073W1B3G1 (8.5mm dia x 2.5mm thick clear pads)
    grip_dia: float = 9.0           # +0.5mm easy centering pocket
    grip_depth: float = 1.3         # leaves ~1.2mm soft silicone proud for high-shear van grip

    # Fasteners: B0D3VHXQH5 (M2.5 inserts) + B0B88RFGY9 (M2.5 x 8-10mm socket head screws)
    insert_dia: float = 3.65        # ideal melt-in hole for M2.5 knurled brass inserts
    insert_depth: float = 5.0       # leaves 0.8mm solid ceiling + 2.0mm filigree above insert
    screw_thru_dia: float = 2.9     # M2.5 clearance
    screw_head_dia: float = 5.4     # M2.5 socket head cap + 2mm hex driver tunnel (head OD 4.5mm)
    screw_head_depth: float = 2.8   # counterbore depth on tolerance test coupon
    screw_flange_t: float = 5.0     # backplate flange thickness (pairs cleanly with M2.5 x 8-10mm screws)

    # Side USB-C + button + TF + LED access U-notch (open to top edge -> zero bridge!)
    io_slot_len: float = 46.0

    @property
    def outer_w(self) -> float:
        return self.active_w + 2 * self.border_w

    @property
    def outer_h(self) -> float:
        return self.active_h + 2 * self.border_w

    @property
    def pocket_w(self) -> float:
        return self.panel_w + self.panel_tol

    @property
    def pocket_h(self) -> float:
        return self.panel_h + self.panel_tol


P = FrameParams()


# ---------- Shapely -> Manifold3D Helpers ----------


def _poly_to_cross_section(geom: sg.base.BaseGeometry) -> m3d.CrossSection:
    if geom.is_empty:
        return m3d.CrossSection()
    polys: list[sg.Polygon] = []
    if isinstance(geom, sg.Polygon):
        polys = [geom]
    elif isinstance(geom, (sg.MultiPolygon, sg.GeometryCollection)):
        for g in geom.geoms:
            if isinstance(g, sg.Polygon) and not g.is_empty:
                polys.append(g)

    contours: list[list[tuple[float, float]]] = []
    for poly in polys:
        ext = list(poly.exterior.coords)[:-1]
        if len(ext) >= 3:
            if not sg.LinearRing(poly.exterior.coords).is_ccw:
                ext = list(reversed(ext))
            contours.append([(float(x), float(y)) for x, y in ext])
        for interior in poly.interiors:
            hole = list(interior.coords)[:-1]
            if len(hole) >= 3:
                if sg.LinearRing(interior.coords).is_ccw:
                    hole = list(reversed(hole))
                contours.append([(float(x), float(y)) for x, y in hole])
    return m3d.CrossSection(contours)


def extrude_geom(geom: sg.base.BaseGeometry, height: float, z0: float = 0.0) -> m3d.Manifold:
    cs = _poly_to_cross_section(geom)
    solid = m3d.Manifold.extrude(cs, height)
    if abs(z0) > 1e-6:
        solid = solid.translate([0.0, 0.0, z0])
    return solid


def rounded_rect(w: float, h: float, r: float, cx: float = 0.0, cy: float = 0.0) -> sg.Polygon:
    r = max(0.0, min(r, min(w, h) / 2.0 - 0.01))
    box = sg.box(cx - w / 2 + r, cy - h / 2 + r, cx + w / 2 - r, cy + h / 2 - r)
    return box.buffer(r, resolution=16)


def manifold_to_trimesh(man: m3d.Manifold) -> trimesh.Trimesh:
    mesh = man.to_mesh()
    verts = np.array(mesh.vert_properties[:, :3], dtype=np.float64)
    faces = np.array(mesh.tri_verts, dtype=np.int64)
    return trimesh.Trimesh(vertices=verts, faces=faces, process=False)


# ---------- Ornate Baroque Filigree Relief Generator ----------


def _spiral_curve(
    cx: float,
    cy: float,
    r_start: float,
    r_end: float,
    theta0: float,
    theta1: float,
    width: float,
    steps: int = 28,
) -> sg.Polygon:
    ts = np.linspace(0.0, 1.0, steps)
    pts = [
        (
            cx + (r_start + (r_end - r_start) * t) * math.cos(theta0 + (theta1 - theta0) * t),
            cy + (r_start + (r_end - r_start) * t) * math.sin(theta0 + (theta1 - theta0) * t),
        )
        for t in ts
    ]
    return sg.LineString(pts).buffer(width / 2.0, cap_style=1, join_style=1, resolution=8)


def _s_scroll(x0: float, y0: float, length: float, amp: float, width: float) -> sg.Polygon:
    ts = np.linspace(-1.0, 1.0, 32)
    pts = [(x0 + t * (length / 2.0), y0 + amp * math.sin(t * math.pi)) for t in ts]
    return sg.LineString(pts).buffer(width / 2.0, cap_style=1, join_style=1, resolution=8)


def _leaf_petal(cx: float, cy: float, length: float, width: float, angle_deg: float) -> sg.Polygon:
    ts = np.linspace(0.0, 2.0 * math.pi, 24)
    pts = [
        ((length / 2.0) * math.cos(t), (width / 2.0) * math.sin(t) * (0.75 + 0.25 * math.cos(t)))
        for t in ts
    ]
    poly = sa.rotate(sg.Polygon(pts), angle_deg, origin=(0, 0))
    return sa.translate(poly, xoff=cx, yoff=cy)


def build_filigree_pattern(p: FrameParams) -> sg.base.BaseGeometry:
    hw, hh = p.outer_w / 2.0, p.outer_h / 2.0
    aw, ah = p.active_w / 2.0, p.active_h / 2.0
    cx, cy = (aw + hw) / 2.0 + 1.0, (ah + hh) / 2.0 + 1.0

    parts: list[sg.base.BaseGeometry] = []

    # Corner Rosette Medallion + 4 diagonal acanthus petals
    parts.append(sg.Point(cx, cy).buffer(3.2, resolution=16))
    parts.append(sg.Point(cx, cy).buffer(5.6, resolution=18).difference(sg.Point(cx, cy).buffer(4.0, resolution=16)))
    for ang in (45, 135, 225, 315):
        rad = math.radians(ang)
        parts.append(_leaf_petal(cx + 5.8 * math.cos(rad), cy + 5.8 * math.sin(rad), 6.2, 3.0, ang))

    # Corner C-Scroll Volutes
    parts.append(_spiral_curve(cx - 8.5, cy + 1.0, 5.2, 1.8, -0.3, 3.9, 1.9))
    parts.append(_spiral_curve(cx + 1.0, cy - 8.5, 5.2, 1.8, 1.2, 5.4, 1.9))
    parts.append(_spiral_curve(cx - 5.0, cy - 4.5, 3.8, 1.4, 2.2, 6.2, 1.6))

    # Horizontal Rail Vine Scrollwork + Center Crest
    rail_y = (ah + hh) / 2.0 + 0.5
    parts.append(_leaf_petal(0.0, rail_y + 1.2, 8.5, 4.2, 90))
    parts.append(_leaf_petal(6.2, rail_y + 0.5, 7.6, 3.4, 22))
    parts.append(_spiral_curve(11.5, rail_y - 0.8, 4.6, 1.5, 0.2, 4.4, 1.8))

    for seg_x in (24.0, 44.0, 64.0):
        parts.append(_s_scroll(seg_x, rail_y, 20.0, 4.0, 1.8))
        parts.append(_spiral_curve(seg_x - 6.0, rail_y + 2.2, 3.2, 1.1, 0.5, 4.5, 1.5))
        parts.append(_spiral_curve(seg_x + 6.0, rail_y - 2.2, 3.2, 1.1, 3.6, 7.6, 1.5))
        parts.append(_leaf_petal(seg_x, rail_y + 4.8, 5.5, 2.4, 15))
        parts.append(_leaf_petal(seg_x, rail_y - 4.8, 5.5, 2.4, -165))
        parts.append(sg.Point(seg_x + 10.0, rail_y).buffer(1.45, resolution=12))

    # Vertical Rail Vine Scrollwork + Center Crest
    rail_x = (aw + hw) / 2.0 + 0.5
    parts.append(_leaf_petal(rail_x + 1.2, 0.0, 8.5, 4.2, 0))
    parts.append(_leaf_petal(rail_x + 0.5, 6.2, 7.6, 3.4, 68))
    parts.append(_spiral_curve(rail_x - 0.8, 11.5, 4.6, 1.5, 1.8, 6.0, 1.8))

    for seg_y in (23.0, 40.0):
        sv = sa.rotate(_s_scroll(0.0, 0.0, 17.5, 3.8, 1.8), 90, origin=(0, 0))
        parts.append(sa.translate(sv, xoff=rail_x, yoff=seg_y))
        parts.append(_spiral_curve(rail_x + 2.2, seg_y - 5.2, 3.0, 1.1, -0.8, 3.2, 1.5))
        parts.append(_spiral_curve(rail_x - 2.2, seg_y + 5.2, 3.0, 1.1, 2.2, 6.2, 1.5))
        parts.append(_leaf_petal(rail_x + 4.8, seg_y, 5.2, 2.3, 75))
        parts.append(sg.Point(rail_x, seg_y + 8.8).buffer(1.45, resolution=12))

    # Inner Beaded Pearl Fillet around viewing window
    bead_x_span, bead_y_span = aw + 4.2, ah + 4.2
    for bx in np.linspace(0.0, bead_x_span, 24):
        parts.append(sg.Point(bx, bead_y_span).buffer(1.15, resolution=10))
    for by in np.linspace(0.0, bead_y_span, 16):
        parts.append(sg.Point(bead_x_span, by).buffer(1.15, resolution=10))

    q1 = so.unary_union(parts)
    full = so.unary_union([
        q1,
        sa.scale(q1, xfact=-1.0, yfact=1.0, origin=(0, 0)),
        sa.scale(q1, xfact=1.0, yfact=-1.0, origin=(0, 0)),
        sa.scale(q1, xfact=-1.0, yfact=-1.0, origin=(0, 0)),
    ])
    outer_clip = rounded_rect(p.outer_w - 4.4, p.outer_h - 4.4, 7.5)
    inner_keepout = rounded_rect(p.active_w + 5.0, p.active_h + 5.0, 2.0)
    return full.intersection(outer_clip).difference(inner_keepout)


def screw_positions(p: FrameParams) -> list[tuple[float, float]]:
    """6 perimeter M2.5 mounting bosses positioned cleanly outside the 171.1x112.1mm display pocket."""
    sx = p.pocket_w / 2.0 + 7.2
    sy = p.pocket_h / 2.0 + 5.0
    return [(-sx, -sy), (0.0, -sy), (sx, -sy), (-sx, sy), (0.0, sy), (sx, sy)]


def magnet_positions() -> list[tuple[float, float]]:
    """6 recessed 12mm x 3mm N52 magnet pockets on the rear face."""
    return [
        (-68.0, -40.0), (0.0, -40.0), (68.0, -40.0),
        (-68.0, 40.0),  (0.0, 40.0),  (68.0, 40.0),
    ]


def grip_positions() -> list[tuple[float, float]]:
    """6 recessed 8.5mm x 2.5mm silicone anti-slip bumper pockets right beside the magnets."""
    return [
        (-52.0, -40.0), (52.0, -40.0),
        (-52.0, 40.0),  (52.0, 40.0),
        (-68.0, 0.0),   (68.0, 0.0),
    ]


def locating_pin_positions() -> list[tuple[float, float]]:
    """2 asymmetric locating pins so the bezel self-aligns and cannot be mounted upside-down."""
    return [(-93.5, 0.0), (93.5, 34.0)]


# ---------- Part 1: Ornate Filigree Front Bezel ----------


def build_front_bezel(p: FrameParams) -> m3d.Manifold:
    """Print FACE-UP: 100% flat rear face on build plate at Z=0 (ZERO overhangs, ZERO supports)."""
    outer_poly = rounded_rect(p.outer_w, p.outer_h, 9.5)
    window_poly = rounded_rect(p.active_w, p.active_h, 1.5, 0.0, p.active_offset_y)

    # Solid flat structural bezel slab sitting completely flat on the build plate (Z = 0 .. bezel_base_t)
    bezel = extrude_geom(outer_poly.difference(window_poly), p.bezel_base_t, z0=0.0)

    # Stepped classical outer molding rim + inner mat fillet on top face
    z_front = p.bezel_base_t
    outer_rim = outer_poly.difference(rounded_rect(p.outer_w - 4.2, p.outer_h - 4.2, 7.8))
    inner_fillet = rounded_rect(p.active_w + 5.2, p.active_h + 5.2, 2.2, 0.0, p.active_offset_y).difference(window_poly)
    bezel = bezel + extrude_geom(outer_rim, 1.8, z0=z_front)
    bezel = bezel + extrude_geom(inner_fillet, 1.1, z0=z_front)

    # Raised 3D Ornate Filigree Relief (strictly supported by flat slab below)
    filigree_2d = sa.translate(build_filigree_pattern(p), yoff=p.active_offset_y * 0.5)
    filigree_2d = filigree_2d.difference(rounded_rect(p.active_w + 4.4, p.active_h + 4.4, 2.0, 0.0, p.active_offset_y))
    bezel = bezel + extrude_geom(filigree_2d, p.filigree_h, z0=z_front)

    # 6 x M2.5 Heat-Set Insert Holes from bottom face (sized for B0D3VHXQH5 inserts)
    boss_holes = [sg.Point(sx, sy).buffer(p.insert_dia / 2.0, resolution=18) for sx, sy in screw_positions(p)]
    bezel = bezel - extrude_geom(so.unary_union(boss_holes), p.insert_depth + 0.2, z0=-0.2)

    # 2 x Asymmetric Locating Pin Sockets from bottom face (mates with backplate top pins)
    pin_sockets = [sg.Point(px, py).buffer(2.1, resolution=18) for px, py in locating_pin_positions()]
    bezel = bezel - extrude_geom(so.unary_union(pin_sockets), 3.0 + 0.2, z0=-0.2)

    return bezel


# ---------- Part 2: PhotoPainter Universal Magnetic Core Backplate ----------


def build_photopainter_backplate(p: FrameParams) -> m3d.Manifold:
    """Print BACK-DOWN (magnet pockets on build plate, ZERO overhangs, ZERO supports).

    Flush 208.4 x 144.4 mm outer silhouette matching the front bezel:
      - Z = 0.0 .. 4.4 mm:  solid rear floor with 6x magnet & 6x silicone bumper pockets
      - Z = 4.4 .. 16.9 mm: spacious 165 x 106 x 12.5 mm electronics/battery bay
      - Z = 16.9 .. 18.8 mm: upward-facing 171.1 x 112.1 x 1.9 mm recessed glass display pocket
    """
    z_pocket = p.back_wall_t + p.back_cavity_h
    total_h = z_pocket + p.panel_seat_depth

    outer_poly = rounded_rect(p.outer_w, p.outer_h, 9.5)
    cavity_poly = rounded_rect(165.0, 106.0, 4.0)
    pocket_poly = rounded_rect(p.pocket_w, p.pocket_h, 1.2)

    # 1. Solid rear floor (Z = 0 .. 4.4)
    back = extrude_geom(outer_poly, p.back_wall_t, z0=0.0)
    # 2. Main electronics cavity perimeter walls (Z = 4.4 .. 16.9) -> leaves 3.05mm glass support shelf
    back = back + extrude_geom(outer_poly.difference(cavity_poly), p.back_cavity_h, z0=p.back_wall_t)
    # 3. Upward-facing recessed glass display pocket rim (Z = 16.9 .. 18.8) -> zero overhangs!
    back = back + extrude_geom(outer_poly.difference(pocket_poly), p.panel_seat_depth, z0=z_pocket)

    # 2 x Asymmetric Locating Pins on top rim (Z = 18.8 .. 21.2)
    pins = [sg.Point(px, py).buffer(1.9, resolution=18) for px, py in locating_pin_positions()]
    back = back + extrude_geom(so.unary_union(pins), 2.4 + 0.5, z0=total_h - 0.5)

    # Low internal stand-off ribs (2.2mm high) supporting the PhotoPainter PCB above the magnet pockets
    ribs = so.unary_union([
        rounded_rect(12.0, 56.0, 2.0, cx=-45.0, cy=0.0),
        rounded_rect(12.0, 56.0, 2.0, cx=45.0, cy=0.0),
    ])
    back = back + extrude_geom(ribs, 2.2, z0=p.back_wall_t)

    # 6 x Recessed 12mm x 3mm N52 Magnet Pockets (B0F4KQZ164)
    mag_holes = [sg.Point(mx, my).buffer(p.mag_dia / 2.0, resolution=24) for mx, my in magnet_positions()]
    back = back - extrude_geom(so.unary_union(mag_holes), p.mag_depth + 0.2, z0=-0.2)

    # 6 x Recessed 8.5mm Silicone Anti-Slip Bumper Pockets (B073W1B3G1)
    grip_holes = [sg.Point(gx, gy).buffer(p.grip_dia / 2.0, resolution=18) for gx, gy in grip_positions()]
    back = back - extrude_geom(so.unary_union(grip_holes), p.grip_depth + 0.15, z0=-0.15)

    # 6 x Deep Counterbored M2.5 Screw Channels with 45-degree self-supporting transition cones
    # (5.0mm upper flange pairs cleanly with M2.5 x 8-10mm socket head screws from B0B88RFGY9)
    cbore_h = total_h - p.screw_flange_t
    r_big = p.screw_head_dia / 2.0
    r_small = p.screw_thru_dia / 2.0
    cone_h = r_big - r_small  # exact 45-degree cone -> prints cleanly with zero supports!
    for sx, sy in screw_positions(p):
        thru = m3d.Manifold.cylinder(total_h + 1.0, r_small, r_small, 20).translate((sx, sy, -0.5))
        cbore = m3d.Manifold.cylinder(cbore_h + 0.2, r_big, r_big, 24).translate((sx, sy, -0.2))
        cone = m3d.Manifold.cylinder(cone_h, r_big, r_small, 24).translate((sx, sy, cbore_h))
        back = back - thru - cbore - cone

    # Open-top Side I/O Access U-Notch on right edge (USB-C + BOOT/KEY/PWR + microSD + charge LEDs)
    # Opens cleanly all the way to Z = total_h so there is ZERO horizontal bridge!
    io_cut = sg.box(80.0, -p.io_slot_len / 2.0, p.outer_w / 2.0 + 2.0, p.io_slot_len / 2.0)
    back = back - extrude_geom(io_cut, total_h - (p.back_wall_t + 2.5) + 1.0, z0=p.back_wall_t + 2.5)

    # Rear recessed service window (optional access to PWR/KEY buttons + LED status check)
    rear_slot = rounded_rect(26.0, 10.0, 3.0, cx=0.0, cy=0.0)
    back = back - extrude_geom(rear_slot, p.back_wall_t + 1.0, z0=-0.5)

    # Keyhole wall-hanging slot (center-top, clear of magnets)
    keyhole = so.unary_union([
        sg.Point(0.0, 16.0).buffer(4.5, resolution=16),
        sg.box(-2.3, 16.0, 2.3, 26.0),
        sg.Point(0.0, 26.0).buffer(2.3, resolution=14),
    ])
    back = back - extrude_geom(keyhole, p.back_wall_t + 1.0, z0=-0.5)

    # Snap-in tabletop kickstand slot (center-bottom, clear of magnets)
    stand_slot = rounded_rect(24.4, 4.4, 1.0, cx=0.0, cy=-20.0)
    back = back - extrude_geom(stand_slot, p.back_wall_t + 1.0, z0=-0.5)

    return back


# ---------- Part 2B: Pimoroni Inky Impression 7.3" (PIM773) + Adafruit ESP32-S2 Feather Backplate ----------


def build_inky_impression_backplate(p: FrameParams) -> m3d.Manifold:
    """Print BACK-DOWN (magnet pockets on build plate, ZERO overhangs, ZERO supports).

    Flush 208.4 x 144.4 mm outer silhouette that mates directly with the EXISTING
    filigree_front_bezel.stl via the 4 outer corner M2.5 screws (±92.75, ±61.05) and
    both asymmetric locating pins (-93.5, 0) & (93.5, 34):
      - Z = 0.0 .. 4.4 mm:   solid rear floor with 6x 12mm N52 magnets & 6x silicone pads
      - Z = 4.4 .. 19.9 mm:  spacious 166 x 114 x 15.5 mm bay for PIM773 40-pin header +
                             Adafruit ESP32-S2 Feather + 2000-2500mAh LiPo + jumper wires
      - Z = 19.9 .. 22.8 mm: upward-facing 175.0 x 124.2 x 2.9 mm pocket for the PIM773
                             carrier PCB (174.2 x 123.2 mm) + bonded Spectra 6 glass
    """
    inky_cavity_h = 15.5
    inky_pocket_depth = 2.9
    z_pocket = p.back_wall_t + inky_cavity_h
    total_h = z_pocket + inky_pocket_depth

    outer_poly = rounded_rect(p.outer_w, p.outer_h, 9.5)
    cavity_poly = rounded_rect(166.0, 114.0, 4.0)
    # Widened upward-facing pocket for Pimoroni PIM773 carrier PCB (174.2 x 123.2 mm + 0.8-1.0 mm slip)
    inky_pocket_poly = rounded_rect(175.0, 124.2, 2.0)

    # 1. Solid rear floor (Z = 0 .. 4.4)
    back = extrude_geom(outer_poly, p.back_wall_t, z0=0.0)
    # 2. Deep electronics cavity walls (Z = 4.4 .. 19.9) -> leaves 4.5mm/5.1mm PCB support ledge
    back = back + extrude_geom(outer_poly.difference(cavity_poly), inky_cavity_h, z0=p.back_wall_t)
    # 3. Upward-facing PIM773 PCB + glass pocket rim (Z = 19.9 .. 22.8) -> zero overhangs!
    back = back + extrude_geom(outer_poly.difference(inky_pocket_poly), inky_pocket_depth, z0=z_pocket)

    # 2 x Asymmetric Locating Pins on top rim (matches existing filigree_front_bezel.stl!)
    pins = [sg.Point(px, py).buffer(1.9, resolution=18) for px, py in locating_pin_positions()]
    back = back + extrude_geom(so.unary_union(pins), 2.4 + 0.5, z0=total_h - 0.5)

    # Low internal stand-off ribs (2.2mm high) keeping LiPo & Feather S2 above magnet pockets
    ribs = so.unary_union([
        rounded_rect(12.0, 56.0, 2.0, cx=-45.0, cy=0.0),
        rounded_rect(12.0, 56.0, 2.0, cx=45.0, cy=0.0),
    ])
    back = back + extrude_geom(ribs, 2.2, z0=p.back_wall_t)

    # 6 x Recessed 12mm x 3mm N52 Magnet Pockets
    mag_holes = [sg.Point(mx, my).buffer(p.mag_dia / 2.0, resolution=24) for mx, my in magnet_positions()]
    back = back - extrude_geom(so.unary_union(mag_holes), p.mag_depth + 0.2, z0=-0.2)

    # 6 x Recessed 8.5mm Silicone Anti-Slip Bumper Pockets
    grip_holes = [sg.Point(gx, gy).buffer(p.grip_dia / 2.0, resolution=18) for gx, gy in grip_positions()]
    back = back - extrude_geom(so.unary_union(grip_holes), p.grip_depth + 0.15, z0=-0.15)

    # 4 x Corner Counterbored M2.5 Screw Channels (x = ±92.75, y = ±61.05 -> 100% clear of 175mm PCB!)
    # Uses exact 45-degree self-supporting transition cones -> zero supports!
    cbore_h = total_h - p.screw_flange_t
    r_big = p.screw_head_dia / 2.0
    r_small = p.screw_thru_dia / 2.0
    cone_h = r_big - r_small
    corner_screws = [(sx, sy) for sx, sy in screw_positions(p) if abs(sx) > 1.0]
    for sx, sy in corner_screws:
        thru = m3d.Manifold.cylinder(total_h + 1.0, r_small, r_small, 20).translate((sx, sy, -0.5))
        cbore = m3d.Manifold.cylinder(cbore_h + 0.2, r_big, r_big, 24).translate((sx, sy, -0.2))
        cone = m3d.Manifold.cylinder(cone_h, r_big, r_small, 24).translate((sx, sy, cbore_h))
        back = back - thru - cbore - cone

    # Open-top Side I/O Access U-Notch on right edge (USB-C charging/flashing + Feather BOOT button)
    io_cut = sg.box(80.0, -p.io_slot_len / 2.0, p.outer_w / 2.0 + 2.0, p.io_slot_len / 2.0)
    back = back - extrude_geom(io_cut, total_h - (p.back_wall_t + 2.5) + 1.0, z0=p.back_wall_t + 2.5)

    # Keyhole wall-hanging slot (center-top, clear of magnets)
    keyhole = so.unary_union([
        sg.Point(0.0, 16.0).buffer(4.5, resolution=16),
        sg.box(-2.3, 16.0, 2.3, 26.0),
        sg.Point(0.0, 26.0).buffer(2.3, resolution=14),
    ])
    back = back - extrude_geom(keyhole, p.back_wall_t + 1.0, z0=-0.5)

    # Snap-in tabletop kickstand slot (center-bottom, clear of magnets)
    stand_slot = rounded_rect(24.4, 4.4, 1.0, cx=0.0, cy=-20.0)
    back = back - extrude_geom(stand_slot, p.back_wall_t + 1.0, z0=-0.5)

    return back


# ---------- Part 3: Optional Snap-In Tabletop Kickstand ----------


def build_kickstand() -> m3d.Manifold:
    """15-degree angled snap-in tabletop stand (print FLAT on side, zero supports)."""
    profile = sg.Polygon([
        (0.0, 0.0), (54.0, 0.0), (54.0, 7.0),
        (16.0, 12.0), (10.0, 38.0), (0.0, 38.0),
    ])
    tongue = sg.box(-6.2, 28.0, 1.0, 32.0)
    return extrude_geom(so.unary_union([profile, tongue]), 23.6, z0=0.0)


# ---------- Part 4: Bonus Slim Magnetic Adapter Plate for Stock Wood Frame ----------


def build_van_magnet_mount_plate(p: FrameParams) -> m3d.Manifold:
    """Optional slim magnetic mounting plate (166 x 106 x 4.4 mm) that attaches to the
    back of Waveshare's stock solid wood frame via VHB tape or screws — turns the stock
    wood frame into a rock-solid magnetic van-wall / fridge mount in a ~35 min print!
    """
    plate = rounded_rect(166.0, 106.0, 8.0)
    center_cut = rounded_rect(76.0, 44.0, 6.0)  # saves filament & keeps rear stand/controls clear
    solid = extrude_geom(plate.difference(center_cut), 4.4, z0=0.0)

    mags = [
        (-66.0, -36.0), (0.0, -36.0), (66.0, -36.0),
        (-66.0, 36.0),  (0.0, 36.0),  (66.0, 36.0),
    ]
    grips = [
        (-48.0, -36.0), (48.0, -36.0),
        (-48.0, 36.0),  (48.0, 36.0),
        (-66.0, 0.0),   (66.0, 0.0),
    ]
    solid = solid - extrude_geom(
        so.unary_union([sg.Point(x, y).buffer(p.mag_dia / 2.0, resolution=24) for x, y in mags]),
        p.mag_depth + 0.2,
        z0=-0.2,
    )
    solid = solid - extrude_geom(
        so.unary_union([sg.Point(x, y).buffer(p.grip_dia / 2.0, resolution=18) for x, y in grips]),
        p.grip_depth + 0.15,
        z0=-0.15,
    )
    return solid


# ---------- Part 5: 15-Minute Hardware Tolerance Test Coupon ----------


def build_tolerance_test_coupon(p: FrameParams) -> m3d.Manifold:
    """Fast ~15-min print (48 x 30 x 6.4 mm) to test-fit ALL ordered hardware before full print:
      - 1x 12mm x 3mm N52 magnet pocket (B0F4KQZ164)
      - 1x 8.5mm x 2.5mm silicone bumper recess (B073W1B3G1)
      - 1x M2.5 heat-set insert hole (B0D3VHXQH5)
      - 1x M2.5 countersunk screw hole (B0B88RFGY9)
      - Mini raised filigree rosette on top to test 0.16mm relief quality!
    """
    base = rounded_rect(48.0, 30.0, 4.0)
    solid = extrude_geom(base, 6.4, z0=0.0)

    # Mini raised filigree rosette on top-left corner (z=6.4..8.4mm)
    rosette = so.unary_union([
        sg.Point(-15.0, 7.0).buffer(2.8, resolution=16),
        sg.Point(-15.0, 7.0).buffer(5.0, resolution=18).difference(sg.Point(-15.0, 7.0).buffer(3.6, resolution=16)),
        _leaf_petal(-10.0, 7.0, 5.5, 2.6, 0),
        _leaf_petal(-15.0, 2.0, 5.5, 2.6, -90),
    ])
    solid = solid + extrude_geom(rosette, p.filigree_h, z0=6.4)

    # Bottom-face magnet pocket (-11, -5) + silicone grip recess (+4, -5)
    solid = solid - extrude_geom(sg.Point(-11.0, -5.0).buffer(p.mag_dia / 2.0, resolution=24), p.mag_depth + 0.2, z0=-0.2)
    solid = solid - extrude_geom(sg.Point(4.0, -5.0).buffer(p.grip_dia / 2.0, resolution=18), p.grip_depth + 0.15, z0=-0.15)

    # M2.5 heat-set insert test hole (top-right: +16, +7) from top
    solid = solid - extrude_geom(sg.Point(16.0, 7.0).buffer(p.insert_dia / 2.0, resolution=16), p.insert_depth + 0.2, z0=6.4 - p.insert_depth)

    # M2.5 countersunk screw thru-hole (bottom-right: +16, -7)
    solid = solid - extrude_geom(sg.Point(16.0, -7.0).buffer(p.screw_thru_dia / 2.0, resolution=16), 7.5, z0=-0.5)
    solid = solid - extrude_geom(sg.Point(16.0, -7.0).buffer(p.screw_head_dia / 2.0, resolution=18), p.screw_head_depth + 0.2, z0=-0.2)

    return solid


# ---------- 3D Render Preview ----------


def render_preview_png(
    mesh: trimesh.Trimesh,
    out_path: pathlib.Path,
    title: str,
    elev: float = 55,
    azim: float = -65,
    face_color: str = "#c59c54",
) -> None:
    verts, faces = mesh.vertices, mesh.faces
    faces_plot = faces[::max(1, len(faces) // 24000)] if len(faces) > 28000 else faces

    fig = plt.figure(figsize=(8, 6), dpi=150, facecolor="#f7f5f0")
    ax = fig.add_subplot(111, projection="3d", facecolor="#f7f5f0")

    tris = verts[faces_plot]
    v0, v1, v2 = tris[:, 0], tris[:, 1], tris[:, 2]
    normals = np.cross(v1 - v0, v2 - v0)
    normals = normals / np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-9)
    light = np.array([0.35, -0.45, 0.82])
    light /= np.linalg.norm(light)
    shade = np.clip(0.38 + 0.62 * np.abs(normals @ light), 0.25, 1.0)
    base_rgb = np.array(matplotlib.colors.to_rgb(face_color))
    colors = np.clip(shade[:, None] * base_rgb[None, :], 0, 1)

    ax.add_collection3d(Poly3DCollection(tris, facecolors=colors, linewidths=0.0, edgecolor="none"))
    bmin, bmax = mesh.bounds
    center = (bmin + bmax) / 2.0
    span = float(np.max(bmax - bmin)) * 0.56
    ax.set_xlim(center[0] - span, center[0] + span)
    ax.set_ylim(center[1] - span, center[1] + span)
    ax.set_zlim(center[2] - span * 0.5, center[2] + span * 0.5)
    ax.view_init(elev=elev, azim=azim)
    ax.set_axis_off()
    ax.set_title(title, fontsize=12.5, fontweight="bold", color="#1b1a18", pad=6)
    plt.tight_layout()
    plt.savefig(out_path, dpi=150, facecolor="#f7f5f0")
    plt.close(fig)


def main() -> None:
    STL_DIR.mkdir(parents=True, exist_ok=True)
    RENDER_DIR.mkdir(parents=True, exist_ok=True)

    outputs = [
        ("filigree_front_bezel.stl", build_front_bezel(P), "Ornate Filigree Front Bezel (PhotoPainter 7.3\")", 68, -72, "#c59c54", False),
        ("photopainter_magnetic_backplate.stl", build_photopainter_backplate(P), "PhotoPainter Magnetic Core Backplate (Interior)", 58, -55, "#464440", False),
        ("inky_impression_magnetic_backplate.stl", build_inky_impression_backplate(P), "Inky Impression 7.3\" + ESP32-S2 Feather Backplate (Interior)", 58, -55, "#3d4652", False),
        ("tabletop_kickstand.stl", build_kickstand(), "Snap-In Tabletop Kickstand", 35, -50, "#66625c", False),
        ("van_magnet_mount_plate.stl", build_van_magnet_mount_plate(P), "Optional Stock-Wood-Frame Magnetic Van Plate", 60, -65, "#464440", True),
        ("tolerance_test_coupon.stl", build_tolerance_test_coupon(P), "15-Min Hardware Tolerance Test Coupon", 52, -55, "#c59c54", False),
    ]

    for fname, man, title, elev, azim, color, flip_render in outputs:
        tm = manifold_to_trimesh(man)
        out_stl = STL_DIR / fname
        tm.export(out_stl)
        print(f"  -> {fname}: {len(tm.faces)} tris, watertight={tm.is_watertight}, bounds={np.round(tm.extents, 2)} mm")

        render_tm = tm.copy()
        if flip_render:
            render_tm.apply_transform(trimesh.transformations.rotation_matrix(math.pi, [1, 0, 0]))
        render_preview_png(render_tm, RENDER_DIR / f"preview_{out_stl.stem}.png", title, elev=elev, azim=azim, face_color=color)

        if fname == "photopainter_magnetic_backplate.stl":
            rear_tm = tm.copy()
            rear_tm.apply_transform(trimesh.transformations.rotation_matrix(math.pi, [1, 0, 0]))
            render_preview_png(rear_tm, RENDER_DIR / "preview_photopainter_backplate_magnets.png", "PhotoPainter Backplate (6x 12mm N52 + 6x Silicone Grip)", elev=62, azim=-65, face_color="#464440")

    # Remove old EE04 backplate file so there's zero confusion when slicing
    old_stl = STL_DIR / "magnetic_core_backplate.stl"
    if old_stl.exists():
        old_stl.unlink()

    print("All PhotoPainter STLs and renders built cleanly!")


if __name__ == "__main__":
    main()
