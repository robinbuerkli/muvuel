use objc2::{AnyThread, MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSAboutPanelOptionCredits, NSApplication, NSColor, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSLinkAttributeName, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSTextAlignment,
};
use objc2_foundation::{NSDictionary, NSMutableAttributedString, NSRange, NSString, NSURL};
use tauri::{
    AppHandle, Wry,
    menu::{Menu, MenuEvent, MenuItem, MenuItemKind},
};

const ABOUT: &str = "about-muvuel";

pub fn menu(app: &AppHandle<Wry>) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(application_menu)) = menu.items()?.first() {
        let about = MenuItem::with_id(app, ABOUT, "About Muvuel", true, None::<&str>)?;
        application_menu.insert(&about, 0)?;
        application_menu.remove_at(1)?;
    }
    Ok(menu)
}

pub fn handle_event(app: &AppHandle<Wry>, event: MenuEvent) {
    if event.id().as_ref() == ABOUT {
        let _ = app.run_on_main_thread(show);
    }
}

fn show() {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let author = "Created by Robin Bürkli";
    let website = "rbu.io";
    let repository = "GitHub repository";
    let separator = "  ·  ";
    let text = format!("{author}\n\n{website}{separator}{repository}");
    let credits = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(&text),
    );
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(NSTextAlignment::Center);
    let range = NSRange::new(0, credits.length());
    let links_start = author.encode_utf16().count() + 2;
    // The attributes have the AppKit value types required by their respective keys.
    unsafe {
        credits.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
        credits.addAttribute_value_range(
            NSFontAttributeName,
            &NSFont::systemFontOfSize(12.0),
            range,
        );
        credits.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::labelColor(),
            range,
        );
        for (url, start, label) in [
            ("https://rbu.io/", links_start, website),
            (
                "https://github.com/robinbuerkli/muvuel",
                links_start + website.len() + separator.encode_utf16().count(),
                repository,
            ),
        ] {
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
                credits.addAttribute_value_range(
                    NSLinkAttributeName,
                    &url,
                    NSRange::new(start, label.len()),
                );
            }
        }
        let value: Retained<AnyObject> = credits.into_super().into_super().into_super();
        let options = NSDictionary::from_retained_objects(&[NSAboutPanelOptionCredits], &[value]);
        NSApplication::sharedApplication(main).orderFrontStandardAboutPanelWithOptions(&options);
    }
}
