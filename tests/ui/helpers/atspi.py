"""AT-SPI accessibility tree query helpers."""

import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


class AtSpiHelper:
    """Queries the AT-SPI accessibility tree for a running application."""

    def __init__(self, app_name="tililix"):
        self.app_name = app_name
        self._app = None

    def find_app(self):
        """Locate the application in the AT-SPI desktop tree."""
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            child = desktop.get_child_at_index(i)
            if child and self.app_name in (child.get_name() or "").lower():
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
