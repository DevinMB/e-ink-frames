# 3D-Printable Ornate Filigree Magnetic Frame — Waveshare ESP32-S3-PhotoPainter 7.3"

Parametric, watertight, zero-support STLs sized for off-the-shelf hardware:
- **Electronics:** 3 × Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 w/ Battery (`B0FWRJD8HZ`)
- **Magnets:** 6 × 12mm × 3mm N52 neodymium discs per frame (`B0F4KQZ164`)
- **Anti-Slip Pads:** 6 × 8.5mm × 2.5mm clear adhesive silicone bumpers (`B073W1B3G1`) — recessed 1.3mm so ~1.2mm grips vertical metal van walls & fridges
- **Fasteners:** 6 × M2.5 brass heat-set inserts (`B0D3VHXQH5`) + 6 × M2.5 × 8mm socket head cap screws (`B0B88RFGY9`)

---

## What to Print

### Full 3D-Printed Ornate Filigree Magnetic Frame
1. **[`stl/filigree_front_bezel.stl`](stl/filigree_front_bezel.stl)** (`208.4 × 144.4 × 7.8 mm`)
   - Print **FACE-UP** (100% flat rear face on build plate — **zero overhangs, zero supports**).
   - Recommended: **0.16 mm layer height**, 3 walls, 15% gyroid infill.
   - Filament: **PETG** for vehicle/travel frames (won't warp in summer cabin heat!); Silk Gold / Bronze / Wood-Fill / decorative PLA or PETG for indoor frames.
   - Features: Baroque corner acanthus rosettes, symmetrical vine scrollwork, inner pearl fillet, exact `159.4 × 95.4 mm` active aperture, 6× M2.5 heat-set insert holes (`Ø3.65 mm × 5.0 mm`), and 2× asymmetric locating pin sockets.
2. **[`stl/photopainter_magnetic_backplate.stl`](stl/photopainter_magnetic_backplate.stl)** (`208.4 × 144.4 × 21.2 mm` incl. 2.4 mm locating pins)
   - Print **BACK-DOWN** (magnet pockets facing the bed — **zero overhangs, zero supports**).
   - Recommended: **0.20 mm layer height**, 3 walls, 20% gyroid infill.
   - Features: Flush `208.4 × 144.4 mm` outer edge matching the bezel, upward-facing `171.1 × 112.1 × 1.9 mm` recessed glass display pocket over a `165 × 106 × 12.5 mm` PCB/battery bay, open-top 46 mm right-edge I/O U-notch (USB-C + BOOT/KEY/PWR + microSD + charge LEDs, zero bridge), 6× `12.35 × 3.2 mm` magnet pockets, 6× `9.0 × 1.3 mm` silicone grip pockets, 6× 45° self-supporting M2.5 counterbored screw channels (for M2.5 × 8–10 mm screws), 2× asymmetric locating pins, keyhole wall hanger, and kickstand slot.
3. **[`stl/tabletop_kickstand.stl`](stl/tabletop_kickstand.stl)** (`60.2 × 38.0 × 23.6 mm`) *(optional)*
   - Print **FLAT ON ITS SIDE** (zero supports) — snaps into the rear slot for dresser/shelf display.

### Bonus Fast-Backup STL (If Keeping Any Stock Solid Wood Frame)
4. **[`stl/van_magnet_mount_plate.stl`](stl/van_magnet_mount_plate.stl)** (`166.0 × 106.0 × 4.4 mm`)
   - ~35-minute print! Holds 6× `12 × 3 mm` N52 magnets + 6× silicone grip pads and sticks onto the back of Waveshare's stock solid wood frame with VHB tape.

---

## Assembly Prep Checklist
- [ ] Print **1 test set** (`filigree_front_bezel.stl` + `photopainter_magnetic_backplate.stl`) first — verify magnet press-fit (`B0F4KQZ164`), silicone bumper recess (`B073W1B3G1`), and M2.5 insert/screw fit (`B0D3VHXQH5` + `B0B88RFGY9`).
- [ ] Press 6 × **M2.5 brass heat-set inserts** into the front bezel bosses with a soldering iron (~220°C for PLA / ~250°C for PETG).
- [ ] Glue 6 × **12mm × 3mm N52 magnets** into the rear pockets with a tiny drop of CA/superglue (align polarities the same way — optional but nice!) and stick 6 × **clear silicone bumpers** into the adjacent recesses.
- [ ] Once the PhotoPainters arrive, carefully remove the display + PCB + battery from the wood frame, place a thin 1–2 mm EVA foam pad behind the glass panel, seat the electronics in the backplate, and fasten with 6 × **M2.5 × 8mm screws**.

## Tweaking Any Dimension
Edit `FrameParams` at the top of [`generate_frame.py`](generate_frame.py) and re-run:
```bash
uv run --with manifold3d --with shapely --with trimesh --with numpy --with matplotlib python3 generate_frame.py
```
