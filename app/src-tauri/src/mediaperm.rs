//! WebKitGTK refuses `getUserMedia` outright: media streams are off by default and a permission
//! request with no handler is denied, so hands-free voice reported "microphone access was denied"
//! with the microphone working. Turn media streams on for the app's own page and grant audio-only
//! requests from it. Video is never granted, and the in-app browser panes are not touched.

use std::collections::HashSet;
use std::sync::Mutex;

use gtk::glib::object::Cast;
use tauri::Webview;
use webkit2gtk::{
    PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt,
    WebViewExt,
};

static HOOKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub(crate) fn grants(audio: bool, video: bool) -> bool {
    audio && !video
}

fn first_time(label: &str) -> bool {
    HOOKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(label.to_string())
}

pub(crate) fn forget(label: &str) {
    if let Some(set) = HOOKED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        set.remove(label);
    }
}

pub(crate) fn allow_microphone(wv: &Webview) {
    if !first_time(wv.label()) {
        return;
    }
    let label = wv.label().to_string();
    if wv
        .with_webview(|p| {
            let view = p.inner();
            if let Some(settings) = WebViewExt::settings(&view) {
                settings.set_enable_media_stream(true);
            }
            view.connect_permission_request(|_, request| {
                let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() else {
                    return false;
                };
                if grants(media.is_for_audio_device(), media.is_for_video_device()) {
                    request.allow();
                } else {
                    request.deny();
                }
                true
            });
        })
        .is_err()
    {
        forget(&label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_audio_only() {
        assert!(grants(true, false));
        assert!(!grants(true, true));
        assert!(!grants(false, true));
        assert!(!grants(false, false));
    }

    #[test]
    fn hooks_each_window_once_until_it_is_forgotten() {
        assert!(first_time("w-test"));
        assert!(!first_time("w-test"));
        forget("w-test");
        assert!(first_time("w-test"));
        forget("w-test");
    }
}
