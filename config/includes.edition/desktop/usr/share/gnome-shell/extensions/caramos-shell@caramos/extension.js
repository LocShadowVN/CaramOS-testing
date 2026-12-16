import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gio from 'gi://Gio';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as QuickSettings from 'resource:///org/gnome/shell/ui/quickSettings.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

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
        super._init(0.0, 'Góp ý & Hỗ trợ CaramOS');

        const icon = new St.Icon({
            icon_name: 'help-about-symbolic',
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

export default class CaramOSShellExtension extends Extension {
    _syncPanelTheme() {
        if (!Main.panel || !this._ifaceSettings) return;
        const scheme = this._ifaceSettings.get_string('color-scheme');
        if (scheme === 'prefer-dark') {
            Main.panel.remove_style_class_name('caramos-island-light');
        } else {
            Main.panel.add_style_class_name('caramos-island-light');
        }
    }

    enable() {
        this._helpIndicator = new CaramHelpIndicator();
        Main.panel.addToStatusArea('caramos-help', this._helpIndicator, 0, 'right');

        this._quickIndicator = new CaramQuickSettingsIndicator();
        if (Main.panel.statusArea.quickSettings) {
            Main.panel.statusArea.quickSettings.addExternalIndicator(this._quickIndicator);
        }

        if (Main.panel) {
            Main.panel.add_style_class_name('caramos-island-shell');
        }

        try {
            this._ifaceSettings = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
            this._schemeChangedId = this._ifaceSettings.connect('changed::color-scheme', () => {
                this._syncPanelTheme();
            });
            this._syncPanelTheme();
        } catch (e) {
            console.error('[caramos-shell] Không đọc được org.gnome.desktop.interface', e);
        }
    }

    disable() {
        if (this._ifaceSettings && this._schemeChangedId) {
            this._ifaceSettings.disconnect(this._schemeChangedId);
            this._schemeChangedId = null;
            this._ifaceSettings = null;
        }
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
