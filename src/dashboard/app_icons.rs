use gpui_kit::*;
use mactivity::apps::Owner;
use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::c_char,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};

const CACHE_LIMIT: usize = 128;
const MAX_ICON_BYTES: usize = 64 * 64 * 4 + 4096;

pub(super) fn app_icon(
    owner: &Owner,
    edge: Pixels,
    fallback: impl FnOnce() -> AnyElement,
) -> AnyElement {
    let fallback = fallback();
    match owner {
        Owner::App(path)
            if path.is_absolute() && path.extension().is_some_and(|ext| ext == "app") =>
        {
            AppIcon {
                path: path.clone(),
                edge,
                fallback,
            }
            .into_any_element()
        }
        _ => fallback,
    }
}

#[derive(IntoElement)]
struct AppIcon {
    path: PathBuf,
    edge: Pixels,
    fallback: AnyElement,
}

impl RenderOnce for AppIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(image) = cached_icon(self.path, window, cx) {
            img(image)
                .size(self.edge)
                .flex_shrink_0()
                .into_any_element()
        } else {
            self.fallback
        }
    }
}

enum CachedIcon {
    Loading { _task: Task<()> },
    Ready(Option<Arc<RenderImage>>),
}

#[derive(Default)]
struct AppIcons(RefCell<VecDeque<(PathBuf, CachedIcon)>>);

impl Global for AppIcons {}

fn cached_icon(path: PathBuf, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    if !cx.has_global::<AppIcons>() {
        cx.set_global(AppIcons::default());
    }

    let evicted = {
        let mut entries = cx.global::<AppIcons>().0.borrow_mut();
        if let Some(index) = entries.iter().position(|(key, _)| *key == path) {
            let entry = entries.remove(index).unwrap();
            let image = match &entry.1 {
                CachedIcon::Ready(image) => image.clone(),
                CachedIcon::Loading { .. } => None,
            };
            entries.push_back(entry);
            return image;
        }
        (entries.len() == CACHE_LIMIT).then(|| entries.pop_front().unwrap())
    };
    if let Some((_, CachedIcon::Ready(Some(image)))) = evicted {
        cx.drop_image(image, Some(window));
    }

    let bundle = path.clone();
    let svg_renderer = cx.svg_renderer();
    let task = cx.spawn(async move |cx| {
        let path = bundle.clone();
        let image = cx
            .background_executor()
            .spawn(async move {
                let png = native_icon(&bundle)?;
                Image::from_bytes(ImageFormat::Png, png)
                    .to_image_data(svg_renderer)
                    .ok()
            })
            .await;
        cx.update(|cx| {
            let available = image.is_some();
            let mut entries = cx.global::<AppIcons>().0.borrow_mut();
            if let Some((_, entry)) = entries.iter_mut().find(|(key, _)| *key == path) {
                *entry = CachedIcon::Ready(image);
                drop(entries);
                if available {
                    cx.refresh_windows();
                }
            }
        });
    });
    cx.global::<AppIcons>()
        .0
        .borrow_mut()
        .push_back((path, CachedIcon::Loading { _task: task }));
    None
}

unsafe extern "C" {
    fn mactivity_app_icon_png(
        path: *const c_char,
        length: usize,
        output: *mut u8,
        capacity: usize,
    ) -> usize;
}

fn native_icon(path: &Path) -> Option<Vec<u8>> {
    let path = path.as_os_str().as_bytes();
    let mut png = vec![0; MAX_ICON_BYTES];
    // SAFETY: the bridge reads the length-limited path and writes at most png.len() bytes.
    let size = unsafe {
        mactivity_app_icon_png(
            path.as_ptr().cast(),
            path.len(),
            png.as_mut_ptr(),
            png.len(),
        )
    };
    if size == 0 || size > png.len() {
        return None;
    }
    png.truncate(size);
    Some(png)
}

#[cfg(test)]
mod tests {
    use super::{AppIcons, CachedIcon, cached_icon, native_icon};
    use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, div, size};
    use std::path::{Path, PathBuf};

    #[test]
    fn native_bundle_icons_are_distinct_small_pngs() {
        let calculator = native_icon(Path::new("/System/Applications/Calculator.app")).unwrap();
        let text_edit = native_icon(Path::new("/System/Applications/TextEdit.app")).unwrap();
        for png in [&calculator, &text_edit] {
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(&png[16..24], &[0, 0, 0, 64, 0, 0, 0, 64]);
        }
        assert_ne!(calculator, text_edit);
    }

    #[test]
    fn missing_bundle_has_no_icon() {
        assert!(native_icon(Path::new("/dev/null/Mactivity.app")).is_none());
    }

    struct EmptyView;

    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn rendered_icon_and_missing_bundle_are_cached(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        let calculator = PathBuf::from("/System/Applications/Calculator.app");
        let fixture = PathBuf::from("/dev/null/Fixture.app");
        window
            .update(cx, |_, window, cx| {
                for path in [&calculator, &calculator, &fixture] {
                    assert!(cached_icon(path.clone(), window, cx).is_none());
                }
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                let image = cached_icon(calculator.clone(), window, cx).unwrap();
                assert_eq!(image.size(0), size(64.into(), 64.into()));
                assert!(image.as_bytes(0).unwrap()[(32 + 32 * 64) * 4 + 3] > 229);
                assert_eq!(
                    cached_icon(calculator.clone(), window, cx).unwrap().id,
                    image.id
                );
                assert!(cached_icon(fixture.clone(), window, cx).is_none());
                let entries = cx.global::<AppIcons>().0.borrow();
                assert_eq!(entries.len(), 2);
                assert!(matches!(entries.back(), Some((path, CachedIcon::Ready(None))) if path == &fixture));
            })
            .unwrap();
    }
}
