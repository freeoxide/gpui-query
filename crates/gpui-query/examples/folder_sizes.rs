use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, BorrowAppContext as _, Bounds, ClickEvent, Context, Entity, FontWeight, Hsla,
    SharedString, Subscription, TitlebarOptions, Window, WindowAppearance, WindowBounds,
    WindowOptions, div, prelude::*, px, relative, rgb, size,
};
use gpui_query::{
    CachePolicy, InfiniteQueryOptions, InfiniteQueryResource, QueryClient, QueryKey,
    QueryKeyFilter, QueryOptions, QueryResource, QuerySignal, QueryStatus, RetryPolicy,
    fetch_next_page_infinite, use_infinite_query, use_query,
};

const PAGE: usize = 5;
const RETRIES: u32 = 3;

type FolderQuery = Entity<QueryResource<Usage, String>>;
type FileQuery = Entity<InfiniteQueryResource<FilePage, String>>;

#[derive(Clone)]
struct File {
    path: PathBuf,
    bytes: u64,
}

#[derive(Clone)]
struct Usage {
    bytes: u64,
    files: usize,
}

#[derive(Clone)]
struct FilePage {
    files: Vec<File>,
    next: usize,
}

fn walk(root: &Path, cancelled: impl Fn() -> bool) -> Result<Vec<File>, String> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if cancelled() {
            return Err("cancelled".into());
        }
        for entry in std::fs::read_dir(&folder).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let meta = entry.metadata().map_err(|error| error.to_string())?;
            if meta.is_dir() {
                folders.push(entry.path());
            } else {
                files.push(File {
                    path: entry.path(),
                    bytes: meta.len(),
                });
            }
        }
    }
    Ok(files)
}

fn measure(root: &Path, signal: &QuerySignal) -> Result<Usage, String> {
    let files = walk(root, || signal.is_cancelled())?;
    Ok(Usage {
        bytes: files.iter().map(|file| file.bytes).sum(),
        files: files.len(),
    })
}

fn largest_files(root: &Path, skip: usize) -> Result<(FilePage, bool), String> {
    let mut files = walk(root, || false)?;
    files.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    let next = skip + PAGE;
    let has_more = files.len() > next;
    let files = files.into_iter().skip(skip).take(PAGE).collect();
    Ok((FilePage { files, next }, has_more))
}

fn folder_query(path: &Path, cx: &mut Context<FolderSizes>) -> (FolderQuery, Subscription) {
    let path = path.to_path_buf();
    let executor = cx.background_executor().clone();
    use_query(
        QueryOptions::new(key("folder", &path))
            .cache_policy(CachePolicy::StaleWhileRevalidate {
                ttl_ms: 10_000,
                stale_ms: 300_000,
            })
            .retry_policy(RetryPolicy::new(RETRIES)),
        move |signal| {
            let path = path.clone();
            executor.spawn(async move { measure(&path, &signal) })
        },
        cx,
    )
}

fn file_query(path: &Path, cx: &mut Context<FolderSizes>) -> (FileQuery, Subscription) {
    use_infinite_query(
        InfiniteQueryOptions::new(key("files", path)).max_pages(10),
        next_page(path, cx),
        cx,
    )
}

fn next_page(
    path: &Path,
    cx: &Context<FolderSizes>,
) -> impl Fn(Option<&FilePage>) -> gpui::Task<Result<(FilePage, bool), String>> + 'static {
    let path = path.to_path_buf();
    let executor = cx.background_executor().clone();
    move |last_page| {
        let path = path.clone();
        let skip = last_page.map_or(0, |page| page.next);
        executor.spawn(async move { largest_files(&path, skip) })
    }
}

fn key(kind: &str, path: &Path) -> QueryKey {
    QueryKey::from([kind, path.to_string_lossy().as_ref()])
}

struct Folder {
    path: PathBuf,
    query: FolderQuery,
    _subscription: Subscription,
}

impl Folder {
    fn new(path: PathBuf, cx: &mut Context<FolderSizes>) -> Self {
        let (query, _subscription) = folder_query(&path, cx);
        Self {
            path,
            query,
            _subscription,
        }
    }

    fn fetch_if_stale(&mut self, cx: &mut Context<FolderSizes>) {
        (self.query, self._subscription) = folder_query(&self.path, cx);
    }
}

struct FolderSizes {
    folders: Vec<Folder>,
    selected: PathBuf,
    files: FileQuery,
    _files_subscription: Subscription,
}

impl FolderSizes {
    fn new(paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let selected = paths.first().cloned().unwrap_or_default();
        let (files, _files_subscription) = file_query(&selected, cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            folders: paths
                .into_iter()
                .map(|path| Folder::new(path, cx))
                .collect(),
            selected,
            files,
            _files_subscription,
        }
    }

    fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.path == path) {
            folder.fetch_if_stale(cx);
        }
        (self.files, self._files_subscription) = file_query(&path, cx);
        self.selected = path;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let folders = QueryKey::from(["folder"]);
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.invalidate_queries(&QueryKeyFilter::Prefix(&folders), cx);
        });
        for folder in &mut self.folders {
            folder.fetch_if_stale(cx);
        }
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        fetch_next_page_infinite(&self.files, next_page(&self.selected, cx), cx);
    }

    fn folder_rows(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let bytes_in =
            |folder: &Folder| folder.query.read(cx).data().map_or(0, |usage| usage.bytes);
        let largest = self.folders.iter().map(bytes_in).max().unwrap_or(0).max(1);
        let rows = self.folders.iter().enumerate().map(|(index, folder)| {
            let query = folder.query.read(cx);
            let status = match query.status() {
                QueryStatus::LoadingEmpty if query.retry_count() > 0 => {
                    format!("Retry {} of {RETRIES}", query.retry_count())
                }
                QueryStatus::Failure => query.error().cloned().unwrap_or_default(),
                status => status.label().to_string(),
            };
            let usage = query.data().map_or_else(String::new, |usage| {
                format!("{} in {} files", human(usage.bytes), usage.files)
            });
            let path = folder.path.clone();
            let width = bytes_in(folder) as f32 / largest as f32;
            div()
                .id(index)
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_2()
                .cursor_pointer()
                .when(folder.path == self.selected, |row| row.bg(theme.selected))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select(path.clone(), cx);
                }))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().w(px(80.)).child(label(&folder.path)))
                        .child(div().flex_1().text_color(theme.muted).child(usage))
                        .child(
                            div()
                                .text_color(match query.status() {
                                    QueryStatus::Success => theme.muted,
                                    QueryStatus::Failure => theme.error,
                                    _ => theme.accent,
                                })
                                .child(status),
                        ),
                )
                .child(
                    div()
                        .h(px(3.))
                        .bg(theme.border)
                        .child(div().h_full().w(relative(width)).bg(theme.accent)),
                )
        });
        div().flex().flex_col().children(rows.collect::<Vec<_>>())
    }

    fn file_rows(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let query = self.files.read(cx);
        let rows = query
            .pages()
            .iter()
            .flat_map(|page| &page.files)
            .map(|file| {
                let name = file.path.strip_prefix(&self.selected).unwrap_or(&file.path);
                div()
                    .flex()
                    .gap_3()
                    .px_4()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name.to_string_lossy().into_owned()),
                    )
                    .child(div().text_color(theme.muted).child(human(file.bytes)))
            });
        let more = match query.status() {
            QueryStatus::Failure => query.error().cloned().unwrap_or_default(),
            status if status.is_loading() => status.label().to_string(),
            _ if query.has_next_page() => "Load more".to_string(),
            _ => "No more files".to_string(),
        };
        div()
            .flex()
            .flex_col()
            .children(rows.collect::<Vec<_>>())
            .child(
                div()
                    .px_4()
                    .py_2()
                    .flex()
                    .child(
                        button("more", more, theme).on_click(cx.listener(|this, _, _, cx| {
                            if this.files.read(cx).has_next_page() {
                                this.load_more(cx);
                            }
                        })),
                    ),
            )
    }

    fn cache_rows(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut queries = cx.global::<QueryClient>().diagnostics(cx).queries;
        queries.sort_by(|a, b| a.key.cmp(&b.key));
        let cells = |key: String, status: String, age: String, hits: String| {
            div()
                .flex()
                .gap_3()
                .px_4()
                .py_1()
                .child(div().flex_1().min_w_0().truncate().child(key))
                .child(div().w(px(130.)).child(status))
                .child(div().w(px(50.)).child(age))
                .child(div().w(px(50.)).child(hits))
        };
        let rows = queries.into_iter().map(|query| {
            let age = query
                .cache_age_ms
                .map_or_else(|| "-".into(), |ms| format!("{} s", ms / 1000));
            cells(
                query.key,
                query.status.label().into(),
                age,
                query.cache_hits.to_string(),
            )
        });
        div()
            .flex()
            .flex_col()
            .child(
                cells("Key".into(), "Status".into(), "Age".into(), "Hits".into())
                    .text_color(theme.muted),
            )
            .children(rows.collect::<Vec<_>>())
    }
}

impl Render for FolderSizes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window.appearance());
        div()
            .id("folder-sizes")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(px(13.))
            .child(
                section("Folders", &theme).child(
                    button("refresh", "Refresh", &theme)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            )
            .child(self.folder_rows(&theme, cx))
            .child(section("QueryClient", &theme))
            .child(self.cache_rows(&theme, cx))
            .child(section(
                format!("Largest files in {}", label(&self.selected)),
                &theme,
            ))
            .child(self.file_rows(&theme, cx))
    }
}

struct Theme {
    background: Hsla,
    selected: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    error: Hsla,
}

impl Theme {
    fn of(appearance: WindowAppearance) -> Self {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let pick = |on_dark: u32, on_light: u32| rgb(if dark { on_dark } else { on_light }).into();
        Self {
            background: pick(0x0a0a0a, 0xffffff),
            selected: pick(0x1c1c1c, 0xf2f2f2),
            border: pick(0x262626, 0xe5e5e5),
            text: pick(0xfafafa, 0x0a0a0a),
            muted: pick(0xa3a3a3, 0x595959),
            accent: pick(0xf5822e, 0xb54a00),
            error: pick(0xff6b6b, 0xc0272d),
        }
    }
}

fn section(title: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(44.))
        .flex_shrink_0()
        .px_4()
        .border_t_1()
        .border_color(theme.border)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.into()))
}

fn button(
    id: &'static str,
    text: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .child(text.into())
}

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn human(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn main() {
    let mut paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }
    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_global(QueryClient::new());
        let bounds = Bounds::centered(None, size(px(560.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("folder_sizes".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, move |_, cx| {
            cx.new(|cx| FolderSizes::new(paths, cx))
        })
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
