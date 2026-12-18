use std::sync::Arc;

use latch_core::AssetResolver;
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::bridge::BridgeEvent;

pub struct TrayController {
    tray: TrayIcon,
    id_open: MenuId,
    id_toast: MenuId,
    id_quit: MenuId,
}

impl TrayController {
    pub fn create(
        assets: &AssetResolver,
        brand_title: &str,
        tx: UnboundedSender<BridgeEvent>,
    ) -> Option<Self> {
        let icon = load_tray_icon(assets)?;
        let title = if brand_title.trim().is_empty() {
            "Latch"
        } else {
            brand_title.trim()
        };

        let menu = Menu::new();
        let item_open = MenuItem::new(format!("Open {title}"), true, None);
        let item_toast = MenuItem::new("Send Test Toast", true, None);
        let item_quit = MenuItem::new(format!("Quit {title}"), true, None);

        let id_open = item_open.id().clone();
        let id_toast = item_toast.id().clone();
        let id_quit = item_quit.id().clone();

        let _ = menu.append(&item_open);
        let _ = menu.append(&item_toast);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(format!("{title} — MCP Workspace Manager"))
            .with_icon(icon)
            .build()
            .ok()?;

        let tx_click = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                let _ = tx_click.send(BridgeEvent::TrayShow);
            }
        }));

        let id_open_c = id_open.clone();
        let id_toast_c = id_toast.clone();
        let id_quit_c = id_quit.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == id_open_c {
                let _ = tx.send(BridgeEvent::TrayShow);
            } else if event.id == id_toast_c {
                let _ = tx.send(BridgeEvent::TrayTestToast);
            } else if event.id == id_quit_c {
                let _ = tx.send(BridgeEvent::TrayQuit);
            }
        })));

        Some(Self {
            tray,
            id_open,
            id_toast,
            id_quit,
        })
    }

    pub fn update_brand_title(&self, brand_title: &str) {
        let title = if brand_title.trim().is_empty() {
            "Latch"
        } else {
            brand_title.trim()
        };
        let _ = self
            .tray
            .set_tooltip(Some(format!("{title} — MCP Workspace Manager")));
        let _ = (&self.id_open, &self.id_toast, &self.id_quit);
    }
}

fn load_tray_icon(assets: &AssetResolver) -> Option<tray_icon::Icon> {
    let bytes = assets.logo_png_bytes();
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (w, h) = rgba.dimensions();
    tray_icon::Icon::from_rgba(rgba.into_raw(), w, h).ok()
}
