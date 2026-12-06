# Windows titlebar

GPUI 0.2.2 (client decorations, appears_transparent) answers WM_NCHITTEST from window_control_area hitboxes
(Drag=HTCAPTION, Min/Max/Close=HT*BUTTON). Native handling then does drag, double-click maximize, Aero Snap,
Win11 snap layouts, and min/max/restore/close on button release (WM_NCLBUTTONUP).

Gotcha: GPUI feeds WM_NCLBUTTONDOWN to its own mouse listeners and returns 0 (swallowing the native action) if
default_prevented is set. The root div uses track_focus, which calls prevent_default() on mouse down when the root
is hovered. Caption hitboxes therefore use occlude() so the root is not in the hit test. Do not remove it.

Maximize sizing is handled by GPUI: WM_NCCALCSIZE insets the client by the frame thickness on all sides when
maximized (no spill onto neighbouring monitors) and keeps 1px for an auto-hide taskbar. Window::zoom_window() only
ever maximizes (never restores) on Windows, so use native control areas for the Max button, never an on_click.
Resize handles are not drawn when maximized. Unverified on real Windows until dev3.
