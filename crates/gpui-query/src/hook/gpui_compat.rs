#[inline]
pub(crate) fn read_entity<T: 'static, R, C: gpui::AppContext>(
    entity: &gpui::Entity<T>,
    cx: &C,
    f: impl FnOnce(&T, &gpui::App) -> R,
) -> Option<R> {
    Some(entity.read_with(cx, f))
}
