"""AT-SPI accessibility tree query helpers."""

import subprocess
import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


# GTK4 client-side decorations without a compositor: the toplevel's visible
# frame sits this many pixels inside its X window beyond the 5 px transform
# that GTK already folds into WINDOW extents (measured under Xvfb: the "+"
# button reports (1, -5) and is drawn at (17, 11)).
TOPLEVEL_INSET = 12


class AtSpiHelper:
    """Queries the AT-SPI accessibility tree for a running application."""

    def __init__(self, app_name="tililix", pid=None):
        self.app_name = app_name
        self.pid = pid
        self._app = None

    def find_app(self):
        """Locate the application in the AT-SPI desktop tree.

        Matches by name, and by process id too when `pid` was given, so two
        instances on one display (a test-owned one beside the shared one)
        are told apart.
        """
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            child = desktop.get_child_at_index(i)
            if not child or self.app_name not in (child.get_name() or "").lower():
                continue
            if self.pid is not None and child.get_process_id() != self.pid:
                continue
            self._app = child
            return child
        return None

    def find_all_by_role(self, role_name):
        """Find all descendants with the given AT-SPI role name."""
        if self._app is None:
            self.find_app()
        if self._app is None:
            return []
        role = getattr(Atspi.Role, role_name.upper(), None)
        if role is None:
            raise ValueError(f"Unknown AT-SPI role: {role_name}")
        results = []
        self._walk(self._app, role, results)
        return results

    def _walk(self, node, target_role, results):
        """Recursively walk the tree collecting nodes with target_role."""
        try:
            if node.get_role() == target_role:
                results.append(node)
            for i in range(node.get_child_count()):
                child = node.get_child_at_index(i)
                if child:
                    self._walk(child, target_role, results)
        except Exception:
            pass

    def find_by_name(self, name):
        """Find the first descendant whose accessible name matches."""
        if self._app is None:
            self.find_app()
        if self._app is None:
            return None
        return self._find_name_recursive(self._app, name)

    def _find_name_recursive(self, node, name):
        """Recursively search for a node by accessible name."""
        try:
            if node.get_name() == name:
                return node
            for i in range(node.get_child_count()):
                child = node.get_child_at_index(i)
                if child:
                    found = self._find_name_recursive(child, name)
                    if found:
                        return found
        except Exception:
            pass
        return None

    def count_by_role(self, role_name):
        """Count descendants with the given role."""
        return len(self.find_all_by_role(role_name))

    def is_focused(self, node):
        """Check if a node has the FOCUSED state."""
        try:
            state_set = node.get_state_set()
            return state_set.contains(Atspi.StateType.FOCUSED)
        except Exception:
            return False

    def is_showing(self, node):
        """Check if a node has the SHOWING state."""
        try:
            state_set = node.get_state_set()
            return state_set.contains(Atspi.StateType.SHOWING)
        except Exception:
            return False

    def terminal_panes(self):
        """All 'Terminal pane N' groupings, in tree order."""
        return [
            g for g in self.find_all_by_role("grouping")
            if "Terminal pane" in (g.get_name() or "")
        ]

    def showing_terminal_panes(self):
        """Terminal panes whose widgets are currently SHOWING."""
        return [p for p in self.terminal_panes() if self.is_showing(p)]

    def focused_terminal_pane(self):
        """The terminal pane that has keyboard focus, or None."""
        for p in self.terminal_panes():
            if self.is_focused(p):
                return p
        return None

    def named_images(self, name):
        """All nodes with the IMAGE role whose accessible name equals `name`."""
        return [i for i in self.find_all_by_role("image") if (i.get_name() or "") == name]

    def find_button(self, name):
        """First push button whose accessible name equals `name`."""
        for b in self.find_all_by_role("push_button"):
            if (b.get_name() or "") == name:
                return b
        return None

    def screen_center(self, node):
        """Screen coordinates of a node's centre.

        GTK4 reports every SCREEN extent at (0, 0) under Xvfb, so the centre
        is derived from WINDOW extents relative to the node's own surface:
        a popover's outer node is matched by size to one of the process's X
        windows (exact); a toplevel's node is offset from its FRAME plus the
        X window origin and `TOPLEVEL_INSET`.
        """
        rect = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
        surface_rect, (origin_x, origin_y), inset = self._surface_of(node)
        x = origin_x + inset + rect.x - surface_rect.x + rect.width // 2
        y = origin_y + inset + rect.y - surface_rect.y + rect.height // 2
        return x, y

    def _surface_of(self, node):
        """(WINDOW rect of the surface node, X origin, inset) hosting a node.

        Walks the ancestors: the first one whose WINDOW size equals a
        non-toplevel X window of the process is a popover surface (inset 0).
        Otherwise the FRAME is the surface, backed by the largest X window,
        with the client-side-decoration inset added.
        """
        windows = self._x_windows(node.get_process_id())
        largest = max(windows, key=lambda size: size[0] * size[1])
        current = node
        frame = None
        while current is not None:
            comp = current.get_component_iface()
            rect = comp.get_extents(Atspi.CoordType.WINDOW) if comp else None
            if current.get_role() == Atspi.Role.FRAME:
                frame = rect
                break
            if rect is not None and (rect.width, rect.height) in windows \
                    and (rect.width, rect.height) != largest:
                return rect, windows[(rect.width, rect.height)], 0
            current = current.get_parent()
        assert frame is not None, "node has no frame ancestor"
        return frame, windows[largest], TOPLEVEL_INSET

    @staticmethod
    def _x_windows(pid):
        """{(width, height): (x, y)} of every X window owned by `pid`."""
        wids = subprocess.run(
            ["xdotool", "search", "--pid", str(pid)],
            capture_output=True, text=True, timeout=5,
        ).stdout.split()
        windows = {}
        for wid in wids:
            geometry = subprocess.run(
                ["xdotool", "getwindowgeometry", "--shell", wid],
                capture_output=True, text=True, timeout=5,
            ).stdout
            values = dict(line.split("=", 1) for line in geometry.split() if "=" in line)
            size = (int(values.get("WIDTH", 0)), int(values.get("HEIGHT", 0)))
            windows[size] = (int(values.get("X", 0)), int(values.get("Y", 0)))
        assert windows, f"no X window for pid {pid}"
        return windows

    def click_node(self, node, button=1):
        """Move the pointer to a node's centre and click with xdotool."""
        x, y = self.screen_center(node)
        subprocess.run(
            ["xdotool", "mousemove", str(x), str(y), "click", str(button)],
            check=True, timeout=5,
        )
        time.sleep(0.2)

    def hover_node(self, node, from_top=8):
        """Move the pointer onto a node, `from_top` pixels below its top edge.

        Used to reveal hover-only chrome such as a pane's floating header.
        A header reveals on movement, not on the first event that places the
        pointer, so the pointer is nudged after it lands.
        """
        x, y = self.screen_center(node)
        rect = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
        subprocess.run(
            ["xdotool", "mousemove", str(x), str(y - rect.height // 2 + from_top)],
            check=True, timeout=5,
        )
        subprocess.run(
            ["xdotool", "mousemove_relative", "--", "3", "0"], check=True, timeout=5
        )
        time.sleep(0.3)

    def park_pointer(self):
        """Move the pointer to the screen corner so no hover chrome stays revealed."""
        subprocess.run(["xdotool", "mousemove", "2", "2"], check=True, timeout=5)
        time.sleep(0.3)

    def do_action(self, node, index=0):
        """Invoke a node's first AT-SPI action (a button's 'click')."""
        action = node.get_action_iface()
        assert action is not None, f"{node.get_name()} exposes no actions"
        action.do_action(index)
        time.sleep(0.15)

    def page_tabs(self):
        """The tab bar's visible tabs (AdwTab widgets), in strip order.

        A one-tab window hides the bar, so it has none: count tabs through
        the model, not through this.
        """
        return self.find_all_by_role("page_tab")

    def wait_tab_strip_settled(self, timeout=3.0, still_polls=3):
        """Wait until every page tab keeps the same geometry for `still_polls` reads.

        A new tab slides in: the bar reveals itself and grows the tab from
        nothing, so for a few frames the tab is unallocated or moving. Input
        aimed at it then misses: a double-click splits into two single clicks,
        and a popover anchored to it is placed off-screen and closed at once.
        A tab that vanishes between two reads (one closing) counts as moving.
        """
        def geometry():
            self._app = None
            try:
                return [
                    (r.x, r.y, r.width, r.height)
                    for r in (t.get_extents(Atspi.CoordType.WINDOW) for t in self.page_tabs())
                ]
            except GLib.Error:
                return None

        seen = []

        def settled():
            seen.append(geometry())
            last = seen[-still_polls:]
            return (
                len(last) == still_polls
                and last[0] is not None
                and all(g == last[0] for g in last)
            )

        self.wait_for(settled, timeout=timeout, msg="the tab strip to stop moving")

    def wait_for(self, predicate, timeout=2.0, interval=0.1, msg=""):
        """Poll until predicate returns True or timeout expires."""
        deadline = time.monotonic() + timeout
        self._app = None
        while time.monotonic() < deadline:
            self._app = None
            if predicate():
                return
            time.sleep(interval)
        raise AssertionError(
            f"Timed out after {timeout}s waiting for condition{': ' + msg if msg else ''}"
        )
