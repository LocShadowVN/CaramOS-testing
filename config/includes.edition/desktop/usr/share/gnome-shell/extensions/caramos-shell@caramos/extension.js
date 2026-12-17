import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gio from 'gi://Gio';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as QuickSettings from 'resource:///org/gnome/shell/ui/quickSettings.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const RIGHT_PILL_CLASSES = [
    'caramos-right-seg',
    'caramos-right-first',
    'caramos-right-mid',
    'caramos-right-last',
    'caramos-right-only',
];

const ARCMENU_SCHEMA_DIR = '/usr/share/gnome-shell/extensions/arcmenu@arcmenu.com/schemas';

function loadOptionalSettings(schemaId, fallbackDir = null) {
    try {
        const defaultSource = Gio.SettingsSchemaSource.get_default();
        let schema = defaultSource ? defaultSource.lookup(schemaId, true) : null;
        if (!schema && fallbackDir && GLib.file_test(fallbackDir, GLib.FileTest.IS_DIR)) {
            const extSource = Gio.SettingsSchemaSource.new_from_directory(
                fallbackDir,
                defaultSource,
                false
            );
            schema = extSource.lookup(schemaId, true);
        }
        if (schema) {
            return new Gio.Settings({settings_schema: schema});
        }
    } catch (e) {
        console.warn(`[caramos-shell] Không nạp được schema ${schemaId}:`, e);
    }
    return null;
}

function spawnCaramCommand(argv) {
    try {
        const proc = Gio.Subprocess.new(argv, Gio.SubprocessFlags.NONE);
        proc.wait_async(null, () => {});
    } catch (e) {
        console.error(`[caramos-shell] Không thể chạy lệnh: ${argv.join(' ')}`, e);
    }
}

function readPanelAlignIsLeft() {
    try {
        const path = GLib.build_filenamev([GLib.get_home_dir(), '.config', 'caramos', 'panel-align']);
        const [ok, bytes] = GLib.file_get_contents(path);
        if (ok && bytes) {
            return new TextDecoder().decode(bytes).trim() === 'left';
        }
    } catch {
        // Mặc định căn giữa
    }
    return false;
}

function readRecentHelpRequests() {
    try {
        const path = GLib.build_filenamev([
            GLib.get_home_dir(),
            '.local',
            'share',
            'caramos-help',
            'requests.json',
        ]);
        const [ok, bytes] = GLib.file_get_contents(path);
        if (!ok || !bytes) return [];
        const parsed = JSON.parse(new TextDecoder().decode(bytes));
        return Array.isArray(parsed) ? parsed.slice(0, 3) : [];
    } catch {
        return [];
    }
}

const CaramHelpIndicator = GObject.registerClass(
class CaramHelpIndicator extends PanelMenu.Button {
    _init() {
        super._init(0.5, 'Góp ý & Hỗ trợ CaramOS');
        this.add_style_class_name('caramos-help-btn');

        const icon = new St.Icon({
            icon_name: 'help-browser-symbolic',
            fallback_icon_name: 'dialog-question-symbolic',
            style_class: 'system-status-icon caramos-help-icon',
        });
        this.add_child(icon);

        this._rebuildMenu();
        this.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen) {
                this._rebuildMenu();
            }
        });
    }

    _rebuildMenu() {
        this.menu.removeAll();

        const headItem = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        const headBox = new St.BoxLayout({vertical: true});
        headBox.add_child(new St.Label({
            text: 'Góp ý & hỗ trợ CaramOS',
            style_class: 'caramos-help-header',
        }));
        headBox.add_child(new St.Label({
            text: 'Gửi trực tiếp tới cộng đồng & nhà phát triển',
            style_class: 'caramos-help-sub',
        }));
        headItem.add_child(headBox);
        this.menu.addMenuItem(headItem);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._addEntry('Nhờ giúp đỡ', ['/usr/local/bin/caramos-help', '--type', 'os']);
        this._addEntry('Báo lỗi hệ thống', ['/usr/local/bin/caramos-help', '--type', 'bug']);
        this._addEntry('Góp ý cải tiến', ['/usr/local/bin/caramos-help', '--type', 'feedback']);
        this._addEntry('Kiểm tra driver & máy in', ['/usr/local/bin/caramos-driver-check']);

        const recent = readRecentHelpRequests();
        if (recent.length > 0) {
            this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
            this._addEntry(
                `Yêu cầu của bạn (${recent.length} gần nhất)`,
                ['/usr/local/bin/caramos-help', '--requests']
            );
            for (const req of recent) {
                const rawTitle = String(req.title || req.message || 'Báo cáo').slice(0, 38);
                const idLabel = req.id ? `${req.id} · ` : '';
                const badge = req.replied ? ' ✓' : '';
                this._addEntry(`  ${idLabel}${rawTitle}${badge}`, ['/usr/local/bin/caramos-help', '--requests']);
            }
        }

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._addEntry('App Center CaramOS', ['/usr/local/bin/caramos-app-center']);
        this._addEntry('Trung tâm cập nhật CaramOS', ['/usr/local/bin/caramos-update-center']);
        this._addEntry('Hướng dẫn làm quen CaramOS', ['/usr/local/bin/caramos-help', '--guide']);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._addEntry('Đổi thanh tác vụ: Giữa ↔ Trái', ['/usr/local/bin/caramos-ui', 'control', 'toggle-panel-layout']);
        this._addEntry('Chọn màu nhấn CaramOS', ['/usr/local/bin/caramos-help', '--accent-picker']);
        this._addEntry('Việt Nam mỗi ngày (Hình nền động)', ['/usr/local/bin/caramos-ui', 'daily-wallpaper', '--enable']);
        this._addEntry('Khôi phục giao diện CaramOS', ['/usr/local/bin/caramos-ui', 'restore-look']);
    }

    _addEntry(label, argv) {
        const item = new PopupMenu.PopupMenuItem(label);
        item.connect('activate', () => spawnCaramCommand(argv));
        this.menu.addMenuItem(item);
    }
});

const DockAlignToggle = GObject.registerClass(
class DockAlignToggle extends QuickSettings.QuickToggle {
    _init() {
        const isLeft = readPanelAlignIsLeft();
        super._init({
            title: 'Thanh tác vụ',
            subtitle: isLeft ? 'Căn trái' : 'Căn giữa',
            iconName: 'view-grid-symbolic',
            toggleMode: true,
            checked: isLeft,
        });
        this.connect('clicked', () => {
            spawnCaramCommand(['/usr/local/bin/caramos-ui', 'control', 'toggle-panel-layout']);
            this.subtitle = this.checked ? 'Căn trái' : 'Căn giữa';
        });
    }
});

const CaramQuickSettingsIndicator = GObject.registerClass(
class CaramQuickSettingsIndicator extends QuickSettings.SystemIndicator {
    _init() {
        super._init();
        this._toggle = new DockAlignToggle();
        this.quickSettingsItems.push(this._toggle);
    }

    destroy() {
        this.quickSettingsItems.forEach(item => item.destroy());
        super.destroy();
    }
});

function hasVisibleContent(box) {
    if (!box || !box.visible) return false;
    return box.get_children().some(child => {
        if (!child.visible) return false;
        try {
            const [, natW] = child.get_preferred_width(-1);
            return natW > 0;
        } catch {
            return true;
        }
    });
}

export default class CaramOSShellExtension extends Extension {
    _connect(obj, signal, handler) {
        if (!obj) return;
        const id = obj.connect(signal, handler);
        this._signals.push([obj, id]);
    }

    _scheduleRightIslandSync() {
        if (this._idleSyncId) return;
        this._idleSyncId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._idleSyncId = 0;
            this._updateRightIslandClasses();
            this._centerArcMenuButton();
            return GLib.SOURCE_REMOVE;
        });
    }

    _centerArcMenuButton() {
        const arcBtn = Main.panel?.statusArea?.ArcMenu;
        if (!arcBtn) return;
        const box = arcBtn.get_first_child?.();
        if (box) {
            box.x_align = Clutter.ActorAlign.CENTER;
            box.y_align = Clutter.ActorAlign.CENTER;
        }
    }

    _watchBoxChildren(box) {
        if (!box) return;
        const watchChild = child => {
            if (!child || this._watchedChildren.has(child)) return;
            this._watchedChildren.add(child);
            this._connect(child, 'notify::visible', () => this._scheduleRightIslandSync());
        };
        box.get_children().forEach(watchChild);
        this._connect(box, 'child-added', (_container, child) => {
            watchChild(child);
            this._scheduleRightIslandSync();
        });
        this._connect(box, 'child-removed', () => this._scheduleRightIslandSync());
        this._connect(box, 'notify::visible', () => this._scheduleRightIslandSync());
    }

    _getRightIslandActors() {
        if (!Main.panel) return [];
        // Thứ tự khớp panel-element-positions (stackedBR): Tray/IME → Đồng hồ → QuickSettings → (?)
        return [
            {actor: Main.panel._rightBox, isContainer: true},
            {actor: Main.panel.statusArea?.dateMenu?.container, isContainer: false},
            {actor: Main.panel.statusArea?.quickSettings?.container, isContainer: false},
            {actor: Main.panel._centerBox, isContainer: true},
        ];
    }

    _clearRightIslandClasses() {
        for (const {actor} of this._getRightIslandActors()) {
            if (!actor) continue;
            for (const cls of RIGHT_PILL_CLASSES) {
                actor.remove_style_class_name(cls);
            }
        }
    }

    _updateRightIslandClasses() {
        const entries = this._getRightIslandActors();
        const active = [];
        for (const {actor, isContainer} of entries) {
            if (!actor) continue;
            for (const cls of RIGHT_PILL_CLASSES) {
                actor.remove_style_class_name(cls);
            }
            const shown = isContainer ? hasVisibleContent(actor) : Boolean(actor.visible);
            if (shown) {
                active.push(actor);
            }
        }
        if (active.length === 0) return;
        if (active.length === 1) {
            active[0].add_style_class_name('caramos-right-seg');
            active[0].add_style_class_name('caramos-right-only');
            return;
        }
        active.forEach((actor, idx) => {
            actor.add_style_class_name('caramos-right-seg');
            if (idx === 0) {
                actor.add_style_class_name('caramos-right-first');
            } else if (idx === active.length - 1) {
                actor.add_style_class_name('caramos-right-last');
            } else {
                actor.add_style_class_name('caramos-right-mid');
            }
        });
    }

    _syncExtensionThemes(isDark) {
        if (this._dingSettings) {
            try {
                if (this._dingSettings.get_boolean('dark-text-in-labels') === isDark) {
                    this._dingSettings.set_boolean('dark-text-in-labels', !isDark);
                }
            } catch {
                // Bỏ qua nếu DING không có khóa tương ứng
            }
        }
        if (this._arcSettings) {
            try {
                const target = isDark
                    ? {
                        'menu-background-color': 'rgba(41, 31, 37, 0.96)',
                        'menu-foreground-color': 'rgb(242, 239, 233)',
                        'menu-border-color': 'rgba(255, 255, 255, 0.14)',
                        'menu-separator-color': 'rgba(255, 255, 255, 0.10)',
                        'menu-item-hover-bg-color': 'rgba(245, 158, 33, 0.24)',
                        'menu-item-hover-fg-color': 'rgb(255, 255, 255)',
                        'menu-item-active-bg-color': 'rgb(245, 158, 33)',
                        'menu-item-active-fg-color': 'rgb(31, 24, 18)',
                    }
                    : {
                        'menu-background-color': 'rgba(244, 241, 234, 0.96)',
                        'menu-foreground-color': 'rgb(35, 38, 30)',
                        'menu-border-color': 'rgba(31, 79, 50, 0.16)',
                        'menu-separator-color': 'rgba(31, 79, 50, 0.12)',
                        'menu-item-hover-bg-color': 'rgba(245, 158, 33, 0.24)',
                        'menu-item-hover-fg-color': 'rgb(31, 55, 38)',
                        'menu-item-active-bg-color': 'rgb(245, 158, 33)',
                        'menu-item-active-fg-color': 'rgb(255, 255, 255)',
                    };
                if (!this._arcSettings.get_boolean('override-menu-theme')) {
                    this._arcSettings.set_boolean('override-menu-theme', true);
                }
                for (const [key, val] of Object.entries(target)) {
                    if (this._arcSettings.get_string(key) !== val) {
                        this._arcSettings.set_string(key, val);
                    }
                }
            } catch {
                // Bỏ qua nếu ArcMenu thay đổi khóa
            }
        }
    }

    _syncPanelTheme() {
        if (!Main.panel || !this._ifaceSettings) return;
        const isDark = this._ifaceSettings.get_string('color-scheme') === 'prefer-dark';
        if (isDark) {
            Main.panel.remove_style_class_name('caramos-island-light');
        } else {
            Main.panel.add_style_class_name('caramos-island-light');
        }
        this._syncExtensionThemes(isDark);
    }

    enable() {
        this._signals = [];
        this._timeouts = [];
        this._watchedChildren = new WeakSet();
        this._idleSyncId = 0;

        // Đặt nút (?) vào centerBox (được Dash-to-Panel xếp ở ngoài cùng bên phải trong đảo phải, chuẩn CaramOS gốc)
        this._helpIndicator = new CaramHelpIndicator();
        Main.panel.addToStatusArea('caramos-help', this._helpIndicator, 0, 'center');

        this._quickIndicator = new CaramQuickSettingsIndicator();
        if (Main.panel.statusArea.quickSettings) {
            Main.panel.statusArea.quickSettings.addExternalIndicator(this._quickIndicator);
        }

        if (Main.panel) {
            Main.panel.add_style_class_name('caramos-island-shell');
            this._watchBoxChildren(Main.panel._rightBox);
            this._watchBoxChildren(Main.panel._centerBox);
            this._watchBoxChildren(Main.panel._leftBox);
            this._connect(Main.panel.statusArea?.dateMenu?.container, 'notify::visible', () =>
                this._scheduleRightIslandSync()
            );
            this._connect(Main.panel.statusArea?.quickSettings?.container, 'notify::visible', () =>
                this._scheduleRightIslandSync()
            );
            this._connect(Main.panel, 'child-added', () => this._scheduleRightIslandSync());
            this._connect(Main.panel, 'child-removed', () => this._scheduleRightIslandSync());
        }

        this._ifaceSettings = loadOptionalSettings('org.gnome.desktop.interface');
        this._arcSettings = loadOptionalSettings('org.gnome.shell.extensions.arcmenu', ARCMENU_SCHEMA_DIR);
        this._dingSettings = loadOptionalSettings('org.gnome.shell.extensions.ding');

        if (this._ifaceSettings) {
            this._connect(this._ifaceSettings, 'changed::color-scheme', () => {
                this._syncPanelTheme();
            });
            this._syncPanelTheme();
        }

        this._scheduleRightIslandSync();
        for (const delayMs of [600, 2000]) {
            const tid = GLib.timeout_add(GLib.PRIORITY_DEFAULT, delayMs, () => {
                this._timeouts = this._timeouts.filter(id => id !== tid);
                this._updateRightIslandClasses();
                this._centerArcMenuButton();
                return GLib.SOURCE_REMOVE;
            });
            this._timeouts.push(tid);
        }
    }

    disable() {
        if (this._idleSyncId) {
            GLib.Source.remove(this._idleSyncId);
            this._idleSyncId = 0;
        }
        for (const tid of this._timeouts || []) {
            GLib.Source.remove(tid);
        }
        this._timeouts = [];

        for (const [obj, id] of this._signals || []) {
            try {
                obj.disconnect(id);
            } catch {
                // Actor có thể đã bị hủy khi tắt phiên
            }
        }
        this._signals = [];
        this._watchedChildren = null;

        this._ifaceSettings = null;
        this._arcSettings = null;
        this._dingSettings = null;

        this._clearRightIslandClasses();

        if (Main.panel) {
            Main.panel.remove_style_class_name('caramos-island-shell');
            Main.panel.remove_style_class_name('caramos-island-light');
        }
        if (this._quickIndicator) {
            this._quickIndicator.destroy();
            this._quickIndicator = null;
        }
        if (this._helpIndicator) {
            this._helpIndicator.destroy();
            this._helpIndicator = null;
        }
    }
}
