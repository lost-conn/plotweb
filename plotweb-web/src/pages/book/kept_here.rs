//! Small things a page keeps on this device alone, per project: where the timeline was
//! left, whose connections were shown. Text under a key, in `localStorage` on the web and in
//! the app's own store on the desktop. Losing one loses nothing of the author's.

/// Put `text` away under `key`.
pub(super) fn keep(key: String, text: String) {
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(&key, &text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        if let Ok(backend) = crate::local_store::backend().await {
            let _ = backend.put(&key, text.as_bytes()).await;
        }
    });
}

/// Hand `take` what is under `key`, if anything: at once on the web, a moment later on the
/// desktop, so `take` asks whether the page is still open.
pub(super) fn find(key: String, take: impl FnOnce(String) + 'static) {
    #[cfg(target_arch = "wasm32")]
    if let Some(text) = crate::platform::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(&key).ok().flatten())
    {
        take(text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let stored = match crate::local_store::backend().await {
            Ok(backend) => backend.get(&key).await.ok().flatten(),
            Err(_) => None,
        };
        if let Some(text) = stored.and_then(|bytes| String::from_utf8(bytes).ok()) {
            take(text);
        }
    });
}
