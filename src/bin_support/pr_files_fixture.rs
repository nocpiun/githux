use crate::auth::{memory::InMemoryCredentialStore, token::Pat};
use crate::data::{AccountService, pr_files::FilesSession};
use crate::domain::repository::RepositoryLocator;
use crate::github::{GitHubClient, pr_files::Target};
use crate::network::{
    cancel::CancellationToken,
    executor::BackgroundExecutor,
    transport::{HttpMethod, HttpRequest, HttpResponse, Transport, TransportError},
};
use crate::storage::accounts::AccountDatabaseConfig;
use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const FILES: &str = include_str!("../github/pr_files/fixtures/changed_files.json");
pub const LARGE_CONTEXT_LINES: usize = 5_500;
pub const LARGE_FILE: &str = "src/review/shared_prefix_large.rs";
pub const LONG_LINE_SUFFIX: &str = "end_of_long_line";
pub const FIRST: u64 = 1;
pub const EMPTY: u64 = 2;
pub const ONE_PAGE: u64 = 5;
/// Two pages whose first page carries an expandable context patch.
#[cfg(test)]
pub const TWO_PAGES_WITH_CONTEXT: u64 = 6;
pub const CONTEXT_LINE: &str = "pub mod issue_detail;";

fn context_fixture() -> (String, String, String) {
    use std::fmt::Write as _;
    let mut source = String::new();
    let mut patch = String::new();
    for number in 1..=1020 {
        if number == 37 {
            patch.push_str("@@ -37,6 +37,10 @@ pub mod avatar;");
        } else if number == 994 {
            patch.push_str("\n@@ -990,6 +994,17 @@ impl Shell {");
        }
        let line = match number {
            50 => CONTEXT_LINE.to_owned(),
            51 => format!(
                "// {}",
                "a long unchanged line for wrap and copy. ".repeat(16)
            ),
            _ => format!("// Source line {number}"),
        };
        writeln!(source, "{line}").unwrap();
        let kind = match number {
            37..=39 | 44..=46 | 994..=996 | 1008..=1010 => ' ',
            40..=43 | 997..=1007 => '+',
            _ => continue,
        };
        write!(patch, "\n{kind}{line}").unwrap();
    }
    let mut hash = sha1_smol::Sha1::new();
    hash.update(format!("blob {}\0", source.len()).as_bytes());
    hash.update(source.as_bytes());
    (source, patch, hash.digest().to_string())
}

#[derive(Debug)]
pub struct FilesTransport {
    #[cfg(test)]
    pub paths: std::sync::Mutex<Vec<String>>,
    fail_next_page: AtomicBool,
    #[cfg(test)]
    pub context_status_once: std::sync::atomic::AtomicU16,
    #[cfg(test)]
    pub files_status_once: std::sync::atomic::AtomicU16,
    /// Stays armed until reset so a speculative page-one read cannot consume
    /// the foreground failure a test is about to inject.
    #[cfg(test)]
    pub first_files_status: std::sync::atomic::AtomicU16,
    #[cfg(test)]
    pub hold_context_once: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    #[cfg(test)]
    pub hold_next_files_page: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    #[cfg(test)]
    pub next_files_status: std::sync::atomic::AtomicU16,
    #[cfg(test)]
    pub next_files_no_store: AtomicBool,
    #[cfg(test)]
    pub third_files_failure: AtomicBool,
    /// Answer the next first-page read without a Next link, so a test can refresh a
    /// PR that has since grown.
    #[cfg(test)]
    pub first_page_without_next_once: AtomicBool,
}

impl FilesTransport {
    /// Let the first page-two read succeed, so a test can hold a reusable reply
    /// with a page-three link instead of the default one-shot 503.
    #[cfg(test)]
    pub fn allow_first_next_page(&self) {
        self.fail_next_page.store(false, Ordering::Release);
    }

    fn respond(&self, request: &HttpRequest) -> HttpResponse {
        let mut response = HttpResponse {
            status: 599,
            headers: Default::default(),
            body: "{}".into(),
        };
        let Ok(url) = reqwest::Url::parse(&request.url) else {
            return response;
        };
        #[cfg(test)]
        self.paths.lock().unwrap().push(url.as_str().to_owned());
        if request.method != HttpMethod::Get || url.host_str() != Some("api.github.com") {
            return response;
        }
        match (url.path(), url.query()) {
            ("/user", None) => {
                response.status = 200;
                let second = request.headers.iter().any(|(name, value)| {
                    name.eq_ignore_ascii_case("authorization")
                        && value.ends_with("fixture-account-b")
                });
                response.body = if second {
                    r#"{"id":8,"login":"fixture-b"}"#
                } else {
                    r#"{"id":7,"login":"fixture-a"}"#
                }
                .into();
            }
            ("/repos/example/project/pulls/1/files", Some("per_page=30&page=1")) => {
                #[cfg(test)]
                {
                    let status = self.first_files_status.load(Ordering::Acquire);
                    if status != 200 {
                        response.status = status;
                        return response;
                    }
                }
                response.status = 200;
                let mut files: Vec<serde_json::Value> = serde_json::from_str(FILES).unwrap();
                let mut large_patch = format!(
                    "@@ -1,{0} +1,{0} @@\n-let label = \"older α\";\n+\tlet label = \"newer β\";",
                    LARGE_CONTEXT_LINES + 1,
                );
                for index in 0..LARGE_CONTEXT_LINES {
                    use std::fmt::Write as _;
                    write!(&mut large_patch, "\n const VALUE_{index}: u32 = {index};").unwrap();
                }
                write_large_fixture(&mut files, large_patch);
                files.extend((files.len()..30).map(|index| {
                    serde_json::json!({
                        "filename": format!("docs/notes-{index}.md"), "status": "added",
                        "additions": 1, "deletions": 0, "changes": 1,
                        "patch": "@@ -0,0 +1 @@\n+Notes",
                    })
                }));
                response.body = serde_json::to_string(&files).unwrap();
                #[cfg(test)]
                let grown = !self
                    .first_page_without_next_once
                    .swap(false, Ordering::AcqRel);
                #[cfg(not(test))]
                let grown = true;
                if grown {
                    response.headers.push(("link".into(), "<https://api.github.com/repositories/17/pulls/1/files?per_page=30&page=2>; rel=\"next\"".into()));
                }
            }
            ("/repos/example/project/pulls/1/files", Some("per_page=30&page=2")) => {
                #[cfg(test)]
                {
                    let status = self.next_files_status.load(Ordering::Acquire);
                    if self.next_files_no_store.load(Ordering::Acquire) {
                        response.headers.extend([
                            ("Cache-Control".into(), "private".into()),
                            ("cache-control".into(), "no-store".into()),
                        ]);
                    }
                    if status != 200 {
                        response.status = status;
                        return response;
                    }
                }
                if self.fail_next_page.swap(false, Ordering::AcqRel) {
                    response.status = 503;
                } else {
                    response.status = 200;
                    response.body = serde_json::json!([{
                        "filename": "docs/page-two.md", "status": "added",
                        "additions": 2, "deletions": 0, "changes": 2,
                        "patch": format!("@@ -0,0 +1,2 @@\n+{}\n+{} {LONG_LINE_SUFFIX}", "a".repeat(500), "\u{202e}".repeat(100)),
                    }])
                    .to_string();
                    #[cfg(test)]
                    if self.third_files_failure.load(Ordering::Acquire) {
                        let mut files: Vec<serde_json::Value> =
                            serde_json::from_str(&response.body).unwrap();
                        files.extend((1..30).map(|index| serde_json::json!({
                            "filename": format!("docs/second-page-{index}.md"), "status": "added",
                            "additions": 1, "deletions": 0, "changes": 1,
                            "patch": "@@ -0,0 +1 @@\n+Notes",
                        })));
                        response.body = serde_json::to_string(&files).unwrap();
                        response.headers.push(("link".into(), "<https://api.github.com/repositories/17/pulls/1/files?per_page=30&page=3>; rel=\"next\"".into()));
                    }
                }
            }
            #[cfg(test)]
            ("/repos/example/project/pulls/1/files", Some("per_page=30&page=3"))
                if self.third_files_failure.load(Ordering::Acquire) =>
            {
                response.status = 503;
            }
            ("/repos/example/project/pulls/2/files", Some("per_page=30&page=1")) => {
                response.status = 200;
                response.body = "[]".into();
            }
            ("/repos/example/project/pulls/3/files", Some("per_page=30&page=100")) => {
                response.status = 200;
                let files = (0..30)
                    .map(|index| {
                        serde_json::json!({
                            "filename": format!("assets/file-{index}.bin"), "status": "modified",
                            "additions": 0, "deletions": 0, "changes": 0,
                        })
                    })
                    .collect::<Vec<_>>();
                response.body = serde_json::to_string(&files).unwrap();
            }
            ("/repos/example/project/pulls/4/files", Some("per_page=30&page=1")) => {
                response.status = 200;
                response.body = FILES.into();
                response.headers.push(("link".into(), "<https://api.github.com/repositories/17/pulls/2/files?per_page=30&page=2>; rel=\"next\"".into()));
            }
            // Two-page PR whose first page carries the expandable context patch, so
            // cached navigation and an expansion denial can be combined in one view.
            ("/repos/example/project/pulls/6/files", Some("per_page=30&page=1")) => {
                #[cfg(test)]
                {
                    let status = self.files_status_once.swap(200, Ordering::AcqRel);
                    if status != 200 {
                        response.status = status;
                        return response;
                    }
                }
                let (_, patch, sha) = context_fixture();
                let mut files = vec![serde_json::json!({
                    "filename": "src/ui/pr_files/mod.rs",
                    "status": "modified",
                    "sha": sha,
                    "additions": 15,
                    "deletions": 0,
                    "changes": 15,
                    "patch": patch
                })];
                files.extend((1..30).map(|index| {
                    serde_json::json!({
                        "filename": format!("docs/second-page-{index}.md"),
                        "status": "added",
                        "additions": 1,
                        "deletions": 0,
                        "changes": 1,
                        "patch": "@@ -0,0 +1 @@\n+Notes",
                    })
                }));
                response.status = 200;
                response.body = serde_json::to_string(&files).unwrap();
                response.headers.push(("link".into(), "<https://api.github.com/repositories/17/pulls/6/files?per_page=30&page=2>; rel=\"next\"".into()));
            }
            ("/repos/example/project/pulls/6/files", Some("per_page=30&page=2")) => {
                response.status = 200;
                response.body = serde_json::json!([{
                    "filename": "docs/page-two.md", "status": "added",
                    "additions": 1, "deletions": 0, "changes": 1,
                    "patch": "@@ -0,0 +1 @@\n+Notes",
                }])
                .to_string();
            }
            (path, None) if path.starts_with("/repos/example/project/git/blobs/") => {
                let (text, _, sha) = context_fixture();
                if path.ends_with(&sha) {
                    #[cfg(test)]
                    {
                        let status = self.context_status_once.swap(200, Ordering::AcqRel);
                        if status != 200 {
                            response.status = status;
                            return response;
                        }
                    }
                    use base64::Engine as _;
                    response.status = 200;
                    response.body = serde_json::json!({
                        "sha": sha,
                        "encoding": "base64",
                        "size": text.len(),
                        "content": base64::engine::general_purpose::STANDARD.encode(text),
                    })
                    .to_string();
                }
            }
            ("/repos/example/project/pulls/5/files", Some("per_page=30&page=1")) => {
                #[cfg(test)]
                {
                    let status = self.files_status_once.swap(200, Ordering::AcqRel);
                    if status != 200 {
                        response.status = status;
                        return response;
                    }
                }
                let (_, patch, sha) = context_fixture();
                response.status = 200;
                response.body = serde_json::json!([
                    {
                        "filename": "src/ui/pr_files/mod.rs",
                        "status": "modified",
                        "sha": sha,
                        "contents_url": "https://example.invalid/unused-contents-url",
                        "blob_url": "https://example.invalid/unused-blob-url",
                        "additions": 15,
                        "deletions": 0,
                        "changes": 15,
                        "patch": patch
                    },
                    {
                        "filename": "src/ui/pr_files/navigator.rs",
                        "status": "modified",
                        "additions": 2,
                        "deletions": 1,
                        "changes": 3,
                        "patch": "@@ -1,2 +1,3 @@\n+use ely_core::forms::Input;\n const TREE_ROW_HEIGHT: f32 = 26.0;\n-const FILE_ROW_REMS: f32 = 2.5;\n+const INDENT: f32 = 14.0;"
                    },
                    {
                        "filename": "src/ui/repository/mod.rs",
                        "status": "modified",
                        "additions": 1,
                        "deletions": 0,
                        "changes": 1,
                        "patch": "@@ -92,1 +92,2 @@ pub const TREE_WIDTH: f32 = 268.0;\n pub const TREE_ROW_HEIGHT: f32 = 26.0;\n+// Shared tree density reference"
                    },
                    {
                        "filename": "src/app/pages/mod.rs",
                        "status": "modified",
                        "additions": 1,
                        "deletions": 0,
                        "changes": 1,
                        "patch": "@@ -1,1 +1,2 @@\n pub mod pull_request;\n+pub mod files_changed;"
                    },
                    {
                        "filename": "src/ui/pr_files/toolbar_helpers_with_a_very_long_descriptive_filename.rs",
                        "status": "added",
                        "additions": 3,
                        "deletions": 0,
                        "changes": 3,
                        "patch": "@@ -0,0 +1,3 @@\n+pub fn format_page_scope(page: u32, count: usize) -> String {\n+    format!(\"Page {page} · {count} files\")\n+}"
                    },
                    {
                        "filename": "src/ui/pr_files/diff_header.rs",
                        "previous_filename": "src/ui/pr_files/legacy_header.rs",
                        "status": "renamed",
                        "additions": 3,
                        "deletions": 1,
                        "changes": 4,
                        "patch": "@@ -1,1 +1,3 @@\n-fn legacy_header() {}\n+fn diff_header() {\n+    // Compact single-line header\n+}"
                    },
                    {
                        "filename": "src/ui/pr_files/unused_old_styles.rs",
                        "status": "removed",
                        "additions": 0,
                        "deletions": 2,
                        "changes": 2,
                        "patch": "@@ -1,2 +0,0 @@\n-const OLD_ROW_HEIGHT: f32 = 40.0;\n-const OLD_TRIANGLE: &str = \"▾\";"
                    },
                    {
                        "filename": "docs/pr-files-changed.md",
                        "status": "modified",
                        "additions": 1,
                        "deletions": 0,
                        "changes": 1,
                        "patch": "@@ -5,1 +5,2 @@\n 文件导航按目录分组。\n+工具栏按页面与文件作用域分层。"
                    },
                    {
                        "filename": "README.md",
                        "status": "modified",
                        "additions": 1,
                        "deletions": 1,
                        "changes": 2,
                        "patch": "@@ -10,1 +10,1 @@\n-Old note\n+Updated note"
                    }
                ])
                .to_string();
            }
            _ => {}
        }
        response
    }
}

fn write_large_fixture(files: &mut Vec<serde_json::Value>, large_patch: String) {
    files.extend([
        serde_json::json!({
            "filename": "src/review/shared_prefix_empty.rs", "status": "modified",
            "additions": 0, "deletions": 0, "changes": 0, "patch": "",
        }),
        serde_json::json!({
            "filename": LARGE_FILE, "status": "modified",
            "additions": 1, "deletions": 1, "changes": 2, "patch": large_patch,
        }),
        serde_json::json!({
            "filename": "src/review/shared_prefix_small.rs", "status": "added",
            "additions": 1, "deletions": 0, "changes": 1, "patch": "@@ -0,0 +1 @@\n+fn small() {}",
        }),
    ]);
}

impl Transport for FilesTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > limit {
                return Err(TransportError::ResponseTooLarge { limit });
            }
            Ok(response)
        })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            let response = self.respond(&request);
            #[cfg(test)]
            {
                let hold = if request.url.contains("/git/blobs/") {
                    self.hold_context_once.lock().unwrap().take()
                } else if request.url.ends_with("/pulls/1/files?per_page=30&page=2") {
                    self.hold_next_files_page.lock().unwrap().take()
                } else {
                    None
                };
                if let Some(hold) = hold {
                    let _ = hold.await;
                }
            }
            Ok(response)
        })
    }
}

pub struct Fixture {
    #[cfg(test)]
    pub transport: Arc<FilesTransport>,
    pub executor: Arc<BackgroundExecutor>,
    pub accounts: AccountService,
    _temp: tempfile::TempDir,
}

impl Fixture {
    pub async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let transport = Arc::new(FilesTransport {
            #[cfg(test)]
            paths: std::sync::Mutex::new(Vec::new()),
            fail_next_page: AtomicBool::new(true),
            #[cfg(test)]
            context_status_once: std::sync::atomic::AtomicU16::new(200),
            #[cfg(test)]
            files_status_once: std::sync::atomic::AtomicU16::new(200),
            #[cfg(test)]
            first_files_status: std::sync::atomic::AtomicU16::new(200),
            #[cfg(test)]
            hold_context_once: std::sync::Mutex::new(None),
            #[cfg(test)]
            hold_next_files_page: std::sync::Mutex::new(None),
            #[cfg(test)]
            next_files_status: std::sync::atomic::AtomicU16::new(200),
            #[cfg(test)]
            next_files_no_store: AtomicBool::new(false),
            #[cfg(test)]
            third_files_failure: AtomicBool::new(false),
            #[cfg(test)]
            first_page_without_next_once: AtomicBool::new(false),
        });
        let executor = Arc::new(BackgroundExecutor::new(4));
        let accounts = AccountService::open(
            AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
            Arc::new(InMemoryCredentialStore::new()),
            Arc::new(GitHubClient::new(Default::default(), transport.clone())),
            executor.clone(),
        )
        .await
        .unwrap();
        accounts
            .login(Pat::from_str("fixture-account-a"))
            .await
            .unwrap();
        Self {
            #[cfg(test)]
            transport,
            executor,
            accounts,
            _temp: temp,
        }
    }

    pub fn session(&self, number: u64) -> FilesSession {
        FilesSession::new(
            self.accounts.repo_service().session().unwrap(),
            Target {
                repository: RepositoryLocator::new("example", "project").unwrap(),
                number: number.try_into().unwrap(),
            },
        )
    }
}
