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
        logError(e, `[caramos-shell] Không thể chạy lệnh: ${argv.join(' ')}`);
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

        this._addEntry('Nhờ giúp đỡ / Báo lỗi / Góp ý', ['/usr/local/bin/caramos-help']);
        this._addEntry('Hướng dẫn nhanh CaramOS', ['/usr/local/bin/caramos-help', '--guide']);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._addEntry('Trung tâm Ứng dụng', ['/usr/local/bin/caramos-app-center']);
        this._addEntry('Kiểm tra Driver & Máy in', ['/usr/local/bin/caramos-driver-check']);
        this._addEntry('Trung tâm Cập nhật', ['/usr/local/bin/caramos-update-center']);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._addEntry('Đổi thanh tác vụ: Giữa ↔ Trái', ['/usr/local/bin/caramos-ui', 'control', 'toggle-panel-layout']);
        this._addEntry('Chọn màu nhấn CaramOS', ['/usr/local/bin/caramos-help', '--accent-picker']);
        this._addEntry('Việt Nam mỗi ngày (Bật hình nền động)', ['/usr/local/bin/caramos-ui', 'daily-wallpaper', '--enable']);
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
        super._init({
            title: 'Thanh tác vụ',
            subtitle: 'Giữa ↔ Trái',
            iconName: 'view-grid-symbolic',
            toggleMode: true,
        });
        this.connect('clicked', () => {
            spawnCaramCommand(['/usr/local/bin/caramos-ui', 'control', 'toggle-panel-layout']);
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
    }

    disable() {
        if (Main.panel) {
            Main.panel.remove_style_class_name('caramos-island-shell');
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
