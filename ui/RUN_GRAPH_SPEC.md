# Run Graph & Task Groups UI Spec

Locked-down visual and behavioral rules for the run-page dependency graph and task group blocks.

## 1. Task Group Syntax

- `with group("name", "#hex"):` context manager is the **only** way to group tasks (no `@group` decorator).
- Groups are contiguous by construction: reject nested `with group(...)` blocks and reject reusing a group name in a second `with group(...)` block.
- Every group has a solid color hexcode.

## 2. Cyberpunk Group Frame

- Every task group renders inside a thick solid outer frame filled with the group's hex color.
- **Silhouette:** 45° chamfered corners with **both** a raised top-right tab and a dropped bottom-left tab (the bottom tab prevents the frame from reading like a file folder).
- **Transparent edge gap:** Keep a thin transparent cutout between the solid outer frame and the inner task content so tasks remain visually separated even when a task's status color matches the group color (for example, passing green tasks inside a green group).
- The outer edge gap must be **no larger than the gap between tasks** (2px in the mockups).
- **Aspect ratio:** No wider-than-tall constraint. Group blocks can be wide, square, or tall so pipelines with many sequential groups pack cleanly horizontally.

## 3. Three-Tier Task Group Density Ladder

Each group automatically picks the highest-preference tier that fits the available space:

### Tier 1 — Full-Name Vertical List (Preferred)
- Horizontal, status-colored task names stacked vertically in a single column.
- **No background blocks** behind task names — just the colored text.
- **No ellipsis allowed:** every task must show its entire name without truncation.
- Minimum clickable row height of **24px** on desktop (44px on touch/phones).

![Tier 1 — Full-Name List](tier1-list.png)

### Tier 2 — Individually Clickable Square Grid (Fallback 1)
- Used when a group has too many tasks to fit as a full-name list, while still allowing cells of **at least 24×24px**.
- Solid status-colored square cells with no outlines.
- Equal thin transparent gap between cells and around the outer edge (e.g. 2px).
- Each task cell is individually clickable.

![Tier 2 — 24px Square Grid](tier2-grid-24px.png)

### Tier 3 — Dense Gapless Grid (Fallback 2)
- Used when a group has enough tasks that cells must shrink **below 24×24px**.
- Render cells with **no gaps between tasks** — keep **only** the thin transparent gap around the outer edge between the task block and the group frame.
- Individual tasks are **not** clickable; the entire group block acts as a single click target.

![Tier 3 — Dense 500-Task Gapless Grid](tier3-grid-dense-500.png)

## 4. Dependency Wires (PCB Bus Routing)

- **Group-level edges:** Render dependency wires at the **task group level** — if any task in Group B depends on any task in Group A, draw a wire from Group A to Group B. Group-level cycles are rendered as-is if they occur.
- **Hover highlight:** Hovering a specific task highlights that task's exact dependency subgraph (and dims unrelated tasks/traces).
- **Strict orthogonality:** Every wire segment must be strictly horizontal (0°) or strictly vertical (90°) — no slanted runs.
- **Uniform 45° chamfers:** Every 90° turn must have a 45° diagonal chamfer of the exact same length (e.g. 8px), always present on every turn.
- **PCB bus spacing:** Wires must never overlap. Parallel wires run side-by-side in dedicated bus lanes with separate evenly-spaced port pins on group edges.

![Full Graph — Bettertest 34-Task Pipeline](full-graph-bettertest.png)

![Full Graph — Mixed-Scale ~590-Task Pipeline](full-graph-mixed.png)

## 5. Layout & Interaction Invariants

- **Deterministic layout:** A given pipedef always renders to the exact same graph shape.
- **No initial scrolling:** The graph fits the viewport without scrolling to start.
- **Shared vertical task scroller:** Clicking a group opens the vertical task scroller component (shared with the pipeline view's right-click task scroller).
- **Minimum click targets:** 24×24px on desktop, 44×44px on touch/phones.
- **Solid status colors, no outlines:** Use Bettertest's semantic status fills (`--pass`, `--fail`, `--running`, `--pending`, `--skipped`).
