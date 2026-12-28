// SPDX-License-Identifier: MIT
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const allowPointer = false;
const client = 'io.github.remesis.UnSynapsed.FocusClient';

export default class Focus extends Extension {
    enable() {
        this._epoch = 0;
        this._request = 0;
        this._timer = 0;
        this._signals = [];
        this._watch = Gio.bus_watch_name_on_connection(
            Gio.DBus.session, client, Gio.BusNameWatcherFlags.NONE,
            (_bus, _name, owner) => this._start(owner), () => this._stop());
    }

    disable() {
        Gio.bus_unwatch_name(this._watch);
        this._stop();
    }

    _start(owner) {
        this._stop();
        this._owner = owner;
        const changed = () => this._focus();
        for (const [object, signal] of [
            [global.display, 'notify::focus-window'],
            [global.stage, 'notify::key-focus'],
            [Main.overview, 'showing'], [Main.overview, 'hidden'],
            [Main.sessionMode, 'updated'],
        ])
            this._signals.push([object, object.connect(signal, changed)]);
        this._focus();
    }

    _clear() {
        if (this._timer)
            GLib.Source.remove(this._timer);
        this._timer = 0;
        if (this._window)
            this._window.disconnect(this._fullscreen);
        this._window = null;
    }

    _stop() {
        if (this._owner) {
            Gio.DBus.session.call(this._owner, '/io/github/remesis/UnSynapsed/Focus',
                'io.github.remesis.UnSynapsed.Focus1', 'Report',
                new GLib.Variant('(s)', ['null']), null,
                Gio.DBusCallFlags.NO_AUTO_START, 750, null, null);
        }
        this._request++;
        this._owner = null;
        this._clear();
        for (const [object, signal] of this._signals)
            object.disconnect(signal);
        this._signals = [];
    }

    _focus() {
        this._clear();
        this._epoch++;
        const window = global.display.focus_window;
        if (window) {
            this._window = window;
            this._fullscreen = window.connect('notify::fullscreen', () => this._report());
        }
        this._report();
    }

    _report(pointer = false) {
        if (!this._owner)
            return;
        if (this._timer)
            GLib.Source.remove(this._timer);
        this._timer = 0;
        const request = ++this._request;
        const window = this._window;
        const pid = window?.get_pid();
        const actor = global.stage.get_key_focus();
        const hidden = Main.sessionMode.isLocked || Main.sessionMode.isGreeter ||
            Main.overview.visible || (actor && actor !== global.stage);
        const active = !hidden && pid > 0 && window === global.display.focus_window &&
            window.showing_on_its_workspace();
        const body = active ? {pid, id: this._epoch, fullscreen: window.is_fullscreen()} : null;
        if (allowPointer && pointer && body) {
            const m = Main.layoutManager.monitors[window.get_monitor()];
            if (m) {
                const r = window.get_frame_rect();
                const [x, y] = global.get_pointer();
                body.geometry = [m.x, m.y, m.width, m.height, r.x, r.y, r.width, r.height, x, y].map(Math.round);
            }
        }
        Gio.DBus.session.call(this._owner, '/io/github/remesis/UnSynapsed/Focus',
            'io.github.remesis.UnSynapsed.Focus1', 'Report',
            new GLib.Variant('(s)', [JSON.stringify(body)]), new GLib.VariantType('(u)'),
            Gio.DBusCallFlags.NO_AUTO_START, 750, null, (bus, result) => {
                let delay = 3000;
                try {
                    [delay] = bus.call_finish(result).deepUnpack();
                } catch {
                    // The client may have stopped listening.
                }
                if (request !== this._request)
                    return;
                const sample = allowPointer && delay === 16 && !!body;
                this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT,
                    sample ? 16 : Math.max(150, Math.min(3000, delay)), () => {
                        this._timer = 0;
                        this._report(sample);
                        return GLib.SOURCE_REMOVE;
                    });
            });
    }
}
