//! Only one in-place question is active. Bind it to the window and the actual
//! target (never a row number), and give a double click time to finish.
use gpui::{Context, EntityId, Global};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_millis(350);
const LIMIT: Duration = Duration::from_secs(6);

pub fn early(at: Instant) -> bool { at.elapsed() < WAIT }

#[derive(Default)]
struct Pending(Option<(EntityId, String, Instant)>);
impl Global for Pending {}

pub fn clear<T: 'static>(cx: &mut Context<T>) { cx.set_global(Pending::default()); }

pub fn since<T: 'static>(cx: &Context<T>, key: &str) -> Option<Instant> {
    let (owner, action, at) = cx.try_global::<Pending>()?.0.as_ref()?;
    (*owner == cx.entity_id() && action == key && at.elapsed() < LIMIT).then_some(*at)
}

pub fn label<T: 'static>(cx: &Context<T>, key: &str, normal: String) -> String {
    if since(cx, key).is_some() {
        crate::i18n::tf("gpui.hubbar.click.again", &[("label", normal.into())])
    } else { normal }
}

pub fn accept<T: 'static>(cx: &mut Context<T>, key: String) -> bool {
    if let Some(at) = since(cx, &key) {
        if early(at) { return false }
        clear(cx);
        cx.notify();
        return true
    }
    let owner = cx.entity_id();
    let at = Instant::now();
    cx.set_global(Pending(Some((owner, key, at))));
    cx.notify();
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(LIMIT).await;
        let _ = weak.update(cx, |_, cx| {
            if cx.try_global::<Pending>().and_then(|p| p.0.as_ref()).is_some_and(|v| v.2 == at) {
                clear(cx);
                cx.notify();
            }
        });
    }).detach();
    false
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_target, |_, cx, _| {
    assert!(!accept(cx, "one".into()));
    assert!(!accept(cx, "one".into()));
    cx.global_mut::<Pending>().0.as_mut().unwrap().2 -= WAIT;
    assert!(!accept(cx, "two".into()));
    cx.global_mut::<Pending>().0.as_mut().unwrap().2 -= WAIT;
    assert!(accept(cx, "two".into()));
    assert!(!accept(cx, "two".into()));
});
