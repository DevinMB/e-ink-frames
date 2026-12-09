# 3D-Printed Spectra 6 Frame Design Notes

## Core Architecture (Modular Two-Part Frame)
- **Inner Core / Chassis:** Holds the Seeed 7.3" Spectra 6 display panel, Seeed XIAO ePaper Display Board EE04, 3.7V LiPo battery (JST-PH 2.0), optional microSD breakout, USB-C charging cutout, and rear access to power switch / sync button.
- **Outer Decorative Bezel:** 3D-printed frame with **ornate filigree detailing** (can be printed face-down on a textured plate or upright/resin-printed for crisp relief; metallic gold/bronze/wood-fill PLA or painted finish). Making the bezel snap/screw onto the standard core lets you swap styles per parent if desired.

## Mounting: Embedded Magnets (Van-Life & Fridge Ready)
- **Recommended magnets:** **4–6 × 12mm × 3mm N52 neodymium disc magnets** (one near each corner + optional middle pair), press-fit or superglued into 12.2mm × 3.2mm recessed pockets in the rear backplate.
- **Anti-slide friction (important for vertical van walls):** Magnets resist pulling straight off well, but can slide downward on painted steel unless paired with **thin adhesive silicone/rubber grip pads** (0.5–1mm) flush beside the magnets. Makes it rock solid even on bumpy roads.
- **Tabletop / Wall versatility:** Can mount directly to metal van walls or a refrigerator, plus an optional magnetic/snap-in rear kickstand or keyhole slot for non-metal walls/desks.
- **Safety note:** Keep magnets spaced away from the flexible display ribbon (FPC) and battery pouch (hard plastic rib separating LiPo from magnets).

## Hardware Dimensions to Model Around (To Verify Against Datasheets)
- **Seeed 7.3" Spectra 6 raw panel:** ~170.2 × 111.2 × 0.91 mm outline (active area ~160 × 96 mm).
- **XIAO ePaper Display Board EE04:** compact carrier board with 24-pin/50-pin FPC, USB-C port, power switch, and 3 user buttons.
- **LiPo Battery (2000–3000mAh):** typically ~50 × 34 × 10 mm or ~60 × 40 × 8 mm pouch — leave generous cavity with foam backing so nothing presses on the glass e-ink panel.
