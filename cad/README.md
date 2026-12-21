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
2. **[`stl/board_fit_template.stl`](stl/board_fit_template.stl)** (~30 min) — **print this first**
   - Lay the PhotoPainter board on it **component side down** and screw it on (M2.5 self-tapping into the posts).
   - Pass: all 4 screws start straight, and PWR / BOOT / KEY1 each sit centred in their windows. If anything is off, adjust `BoardParams` in `generate_frame.py` before printing the backplate.
3. **[`stl/photopainter_magnetic_backplate.stl`](stl/photopainter_magnetic_backplate.stl)** (`208.4 × 144.4 × 21.3 mm`, v2) — mates with the existing `filigree_front_bezel.stl`
   - Print **BACK-DOWN**, zero supports, 0.20 mm layers.
   - The board screws to 4 bosses with its components facing the backplate; the display ribbon folds 180° around the glass bottom edge.
   - **KEY1 "next photo"** flexure button in the back, plus paperclip pinholes for **PWR (reset)** and **BOOT**.
   - **USB-C** faces out the back through a window near the top edge, with a chamfered lead-in sized for a cable overmold.
   - Battery bay (63 × 41 × 4.3 mm cell), panel support ribs, 6 magnets + 6 silicone grips, 2 level keyholes, kickstand slot, and 4 corner bezel screws (the bezel's two centre inserts go unused).
4. **[`stl/tabletop_kickstand.stl`](stl/tabletop_kickstand.stl)** (`66.0 × 55.6 × 23.6 mm`) *(optional)*
   - Print **FLAT ON ITS SIDE** (zero supports). Its tab drops into the rear slot and leans the frame back 20° for a shelf or desk.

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
