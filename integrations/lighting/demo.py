"""Private, terminal-only demonstration with five simulated lamps."""
import queue
import sys
import threading

import partner


ZONES = ("Desk", "Left", "Right", "Top", "Rear")


class Lamps:
    """Only a memory-backed fixture. A real owner needs independent readback."""

    def __init__(self):
        self.colors = [(64, 64, 64)] * len(ZONES)
        self.prior = None
        self.last = None

    def frame(self, rgb):
        if self.last is None:
            self.prior = tuple(c if desired is not None else None
                               for c, desired in zip(self.colors, rgb))
        else:
            self.verify()
        self._apply(rgb)
        self.last = rgb

    def verify(self):
        if self.last is None or not self._matches(self.last):
            raise partner.Conflict

    def restore(self):
        self.verify()
        self._apply(self.prior)
        self.last = self.prior = None

    def _matches(self, rgb):
        return all(value is None or self.colors[i] == value for i, value in enumerate(rgb))

    def _apply(self, rgb):
        for i, value in enumerate(rgb):
            if value is not None:
                self.colors[i] = value
        if not self._matches(rgb):
            raise partner.Unknown


class Demo(Lamps):
    def __init__(self):
        super().__init__()
        self.messages = queue.Queue()
        self.offered = False
        self.decision = queue.Queue()

    def pair(self, code):
        print(f"Enter {code} in UnSynapsed.", end="\r", flush=True)

    def approve(self, channels):
        if not self.offered:
            self.offered = True
            self.messages.put(channels)
        try:
            if not self.decision.get_nowait():
                raise ConnectionAbortedError
        except queue.Empty:
            return False
        return True

    def _apply(self, rgb):
        super()._apply(rgb)
        print(" ".join("#%02x%02x%02x" % c for c in self.colors), end="\r", flush=True)

    def connect(self, port):
        try:
            partner.run(port, "Five lamp demo", ZONES, 10, self)
        except (OSError, ValueError, RecursionError, partner.Conflict, partner.Unknown):
            print("Demo connection stopped. Check the port and approvals.")
        finally:
            self.messages.put(None)


def main():
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        sys.exit("Use a private interactive terminal for the pairing code.")
    value = input("Local port shown in UnSynapsed > Lighting\n").strip()
    if len(value) > 5 or not value.isascii() or not value.isdecimal() or not 1 <= int(value) <= 65535:
        sys.exit("Expected a port number.")
    demo = Demo()
    worker = threading.Thread(target=demo.connect, args=(int(value),), daemon=True)
    worker.start()
    channels = demo.messages.get()
    if channels:
        print("Verify the same mapping in UnSynapsed before confirming.")
        for zone, channel in zip(ZONES, channels):
            print(zone, channel or "off")
        demo.decision.put(input("Type yes to run this simulation\n").strip() == "yes")
    worker.join()
    print("Simulation ended.")


if __name__ == "__main__":
    main()
