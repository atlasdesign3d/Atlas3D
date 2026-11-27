# Issue #73: UV tools

Built by GPT-6.1 Sol, version 0.3.1. No new dependencies.

![Actual desktop controls and UV output](uv-parity.png)

Captured with `ATLAS_SETUP=uv-advanced ATLAS_SHOT=/tmp/atlas-uv-advanced.png target/debug/atlas3d`.

To check: select a mesh, press U, then choose **Seam LSCM Unwrap**. On a cube, expect six separate islands. On a cylinder, mark a vertical edge chain with the existing seam command first; expect an open strip. **Relax UVs** keeps island area and position. **Pack UV Islands** equalizes model-area density with one shared final scale. **Inspect UV Stretch** shows relative face area: blue below 0.8, green through 1.2, red above. It measures area, not angular distortion. **Export UV Template…** saves transparent 1024px PNG lines. Replacing an existing file requires the app's confirmation modal. Android uses its app-storage browser.

The core tests cover a slit cylinder's actual conformal edge ratio, disconnected packing/density/margin, singular/nonmanifold input, per-corner OBJ/GLB exchange, scene reopen and history undo/redo. Existing projection and material commands remain available.

Limits: sharp folds above 88 degrees are automatic cuts, as in Unity. Closed, degenerate, flipped or unconverged pieces use separate face projections and report their count; unsuccessful relax leaves the island unchanged. The solver caps at 100,000 nodes and 2,000 iterations. Packing uses square grid cells (less compact than Unity shelves); requested outer padding is capped at a quarter-cell for many islands. At normal island counts, each neighbor has at least twice the requested padding. PNG edges outside the unit square are clamped, not tiled. Android UI/export is wired but has not been run on a device. No claim of complete Unity app parity.

Remote CI is currently unavailable because GitHub account billing blocks runners. Local workspace tests and Clippy plus an independent review are required before opening the PR. `mise` is absent in this repository/environment; use the mandated Cargo checks.
