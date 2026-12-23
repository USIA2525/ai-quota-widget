use crate::providers::WebViewSyncSpec;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::oneshot;
use url::Url;

pub const SYNC_WEBVIEW_LABEL: &str = "sync-webview";
pub const BG_SYNC_WEBVIEW_LABEL: &str = "bg-sync-webview";
pub const BG_SYNC_TIMEOUT_SECS: u64 = 28;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BgSyncOutcome {
    Succeeded,
    AuthRequired,
    TimedOut { last_step: Option<String> },
    SkippedManualOpen,
    SkippedBusy,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BgSyncEvent {
    Succeeded,
    AuthRequired,
}

struct ActiveBgSession {
    provider_id: String,
    sender: Option<oneshot::Sender<BgSyncEvent>>,
    last_step: Option<String>,
}

/// Maps only allowlisted fixed diagnostic step codes to concise Japanese descriptions.
/// Ensures no arbitrary page content, personal data, or tokens can ever enter diagnostics.
pub fn parse_diagnostic_step_from_title(title: &str) -> Option<&'static str> {
    let marker = "[aqw-step:";
    let start = title.rfind(marker)?;
    let rest = &title[start + marker.len()..];
    let end = rest.find(']')?;
    let code = &rest[..end];
    match code {
        "loading" => Some("ページ読み込み中"),
        "chat_loaded" => Some("画面を表示しました (設定ボタンを探索中)"),
        "menu_clicked" => Some("左サイドバーメニューを展開しました (設定を探索中)"),
        "settings_clicked" => Some("設定モーダルを開きました (利用状況/Usage を探索中)"),
        "general_clicked" => Some("一般タブを開きました (利用状況を探索中)"),
        "settings_not_found" => Some("設定ボタンが見つかりませんでした"),
        "usage_not_found" => Some("設定画面内で利用状況項目が見つかりませんでした"),
        "quota_not_found" => Some("Usage モーダル内でクォータ表示を検出できませんでした"),
        "muse_menu_not_found" => Some("メニュー未検出"),
        "muse_modal_not_open" => Some("設定モーダル未展開"),
        "muse_usage_section_not_found" => Some("利用状況セクション未検出"),
        "muse_pct_not_found" => Some("利用状況のパーセント未取得"),
        _ => None,
    }
}

/// Coordinates single-flight silent background WebView sync sessions and tracks
/// whether the interactive `sync-webview` window is genuinely open and visible.
pub struct BgSyncCoordinator {
    active: Mutex<Option<ActiveBgSession>>,
    manual_open: AtomicBool,
}

impl BgSyncCoordinator {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            manual_open: AtomicBool::new(false),
        }
    }

    pub fn set_manual_open(&self, open: bool) {
        self.manual_open.store(open, Ordering::SeqCst);
    }

    pub fn is_manual_open(&self) -> bool {
        self.manual_open.load(Ordering::SeqCst)
    }

    /// Returns true only when the manual `sync-webview` is actively open and visible.
    pub fn is_manual_window_actively_open(&self, app: &AppHandle) -> bool {
        let Some(win) = app.get_webview_window(SYNC_WEBVIEW_LABEL) else {
            self.set_manual_open(false);
            return false;
        };
        let visible = win.is_visible().unwrap_or(false);
        if !visible {
            self.set_manual_open(false);
            return false;
        }
        self.is_manual_open()
    }

    pub fn try_begin(&self, provider_id: &str) -> Option<oneshot::Receiver<BgSyncEvent>> {
        let mut guard = self.active.lock().ok()?;
        if guard.is_some() {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        *guard = Some(ActiveBgSession {
            provider_id: provider_id.to_string(),
            sender: Some(tx),
            last_step: Some("ページ読み込み中".to_string()),
        });
        Some(rx)
    }

    pub fn record_step(&self, provider_id: &str, step_desc: &str) {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(session) = guard.as_mut() {
                if session.provider_id == provider_id {
                    session.last_step = Some(step_desc.to_string());
                }
            }
        }
    }

    pub fn current_step(&self, provider_id: &str) -> Option<String> {
        let guard = self.active.lock().ok()?;
        let session = guard.as_ref()?;
        if session.provider_id == provider_id {
            session.last_step.clone()
        } else {
            None
        }
    }

    pub fn notify(&self, provider_id: &str, event: BgSyncEvent) {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(session) = guard.as_mut() {
                if session.provider_id == provider_id {
                    if let Some(tx) = session.sender.take() {
                        let _ = tx.send(event);
                    }
                }
            }
        }
    }

    pub fn end(&self, provider_id: &str) {
        if let Ok(mut guard) = self.active.lock() {
            if guard
                .as_ref()
                .map(|s| s.provider_id == provider_id)
                .unwrap_or(false)
            {
                *guard = None;
            }
        }
    }

    pub async fn await_outcome(
        &self,
        provider_id: &str,
        rx: oneshot::Receiver<BgSyncEvent>,
        timeout: Duration,
    ) -> BgSyncOutcome {
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(BgSyncEvent::Succeeded)) => BgSyncOutcome::Succeeded,
            Ok(Ok(BgSyncEvent::AuthRequired)) => BgSyncOutcome::AuthRequired,
            Ok(Err(_)) | Err(_) => BgSyncOutcome::TimedOut {
                last_step: self.current_step(provider_id),
            },
        }
    }
}

/// Strictly validates that a sync WebView URL belongs to the provider's allowlisted HTTPS origin.
/// This is the security boundary for `submit_webview_snapshot` IPC access.
pub fn validate_sync_webview_origin(provider_id: &str, url: &Url) -> Result<(), String> {
    if url.scheme() != "https" {
        return Err("only HTTPS origins are permitted for sync WebView".to_string());
    }
    let host = url
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| "missing host in sync WebView URL".to_string())?;

    let allowed = match provider_id {
        "gemini" => host == "gemini.google.com",
        "muse" => host == "muse.ai" || host.ends_with(".muse.ai"),
        "antigravity" => {
            host == "antigravity.google.com" || host.ends_with(".antigravity.google.com")
        }
        _ => false,
    };

    if !allowed {
        return Err(format!(
            "origin '{}' is not allowlisted for provider '{}'",
            host, provider_id
        ));
    }
    Ok(())
}

/// Validates navigation inside the isolated sync WebViews.
/// Permits HTTPS navigation (including Google / Muse authentication redirects) while blocking
/// non-HTTPS schemes (`file:`, `http:`, `javascript:`, etc.).
pub fn is_navigation_allowed(url: &Url) -> bool {
    url.scheme() == "https" || url.as_str() == "about:blank"
}

/// Detects whether a background sync session was redirected to a login / consent page.
pub fn is_auth_redirect_url(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let path = url.path().to_ascii_lowercase();

    if host == "accounts.google.com"
        || host == "consent.google.com"
        || host.starts_with("login.")
        || host.starts_with("auth.")
        || host.starts_with("signin.")
    {
        return true;
    }

    path.starts_with("/login")
        || path.starts_with("/signin")
        || path.starts_with("/auth")
        || path.starts_with("/oauth")
        || path.contains("/servicelogin")
}

fn standard_desktop_user_agent() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    }
    #[cfg(target_os = "macos")]
    {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    }
}

/// Generates a provider-agnostic SPA observer + safe same-window `target="_blank"`/`window.open`
/// navigation script injected into `sync-webview` / `bg-sync-webview`.
fn build_spa_observer_script(is_background: bool) -> String {
    let bg_flag = if is_background { "true" } else { "false" };
    format!(
        r##"(function() {{
  if (window.__AI_QUOTA_WIDGET_OBSERVER__) return;
  window.__AI_QUOTA_WIDGET_OBSERVER__ = true;

  const IS_BACKGROUND = {bg_flag};
  let lastSubmittedSignature = "";
  let debounceTimer = null;
  let submitting = false;
  let bgTicks = 0;
  let openedSettings = false;
  let openedGeneral = false;
  let openedMenu = false;
  const clickedElements = new WeakSet();

  function reportBgStep(stepCode) {{
    if (!IS_BACKGROUND) return;
    const tag = "[aqw-step:" + stepCode + "]";
    if (document.title !== tag) {{
      document.title = tag;
    }}
  }}

  // Safe same-window fallback for window.open() and target="_blank" links (HTTPS only)
  function toSafeHttpsUrl(raw) {{
    if (!raw || typeof raw !== "string") return null;
    try {{
      const parsed = new URL(raw, window.location.href);
      if (parsed.protocol === "https:") return parsed.href;
    }} catch (_) {{}}
    return null;
  }}

  const originalOpen = window.open;
  window.open = function(url) {{
    const safeUrl = toSafeHttpsUrl(url);
    if (safeUrl) {{
      window.location.assign(safeUrl);
      return window;
    }}
    return typeof originalOpen === "function" ? originalOpen.apply(window, arguments) : null;
  }};

  document.addEventListener("click", function(ev) {{
    const target = ev.target && ev.target.closest ? ev.target.closest("a[target='_blank'], a[target='_new']") : null;
    if (!target) return;
    const safeUrl = toSafeHttpsUrl(target.getAttribute("href") || target.href);
    if (safeUrl) {{
      ev.preventDefault();
      window.location.assign(safeUrl);
    }}
  }}, true);

  function detectProviderFromHost() {{
    const host = (window.location.hostname || "").toLowerCase();
    if (host === "gemini.google.com") return "gemini";
    if (host === "muse.ai" || host.endsWith(".muse.ai")) return "muse";
    if (host === "antigravity.google.com" || host.endsWith(".antigravity.google.com")) return "antigravity";
    return null;
  }}

  function isVisibleElement(el) {{
    if (!el || typeof el.getBoundingClientRect !== "function") return false;
    const rect = el.getBoundingClientRect();
    if (rect.width < 6 || rect.height < 6) return false;
    const st = window.getComputedStyle(el);
    return st && st.visibility !== "hidden" && st.display !== "none" && st.pointerEvents !== "none";
  }}

  function dispatchFullClick(el) {{
    if (!el) return false;
    const rect = el.getBoundingClientRect ? el.getBoundingClientRect() : {{ left: 0, top: 0, width: 0, height: 0 }};
    const cx = Math.round(rect.left + rect.width / 2);
    const cy = Math.round(rect.top + rect.height / 2);
    const ptrInit = {{
      bubbles: true,
      cancelable: true,
      composed: true,
      button: 0,
      buttons: 1,
      pointerId: 1,
      pointerType: "mouse",
      isPrimary: true,
      clientX: cx,
      clientY: cy,
    }};
    const mouseInit = {{
      bubbles: true,
      cancelable: true,
      composed: true,
      button: 0,
      buttons: 1,
      clientX: cx,
      clientY: cy,
    }};
    try {{
      el.dispatchEvent(new PointerEvent("pointerdown", ptrInit));
    }} catch (_) {{}}
    try {{
      el.dispatchEvent(new MouseEvent("mousedown", mouseInit));
    }} catch (_) {{}}
    try {{
      el.dispatchEvent(new PointerEvent("pointerup", Object.assign({{}}, ptrInit, {{ buttons: 0 }})));
    }} catch (_) {{}}
    try {{
      el.dispatchEvent(new MouseEvent("mouseup", Object.assign({{}}, mouseInit, {{ buttons: 0 }})));
    }} catch (_) {{}}
    try {{
      el.dispatchEvent(new MouseEvent("click", Object.assign({{}}, mouseInit, {{ buttons: 0 }})));
    }} catch (_) {{
      try {{
        el.click();
      }} catch (_) {{}}
    }}
    return true;
  }}

  function safeClick(el) {{
    if (!el || clickedElements.has(el)) return false;
    clickedElements.add(el);
    return dispatchFullClick(el);
  }}

  function elementText(el) {{
    const t =
      el.innerText ||
      el.textContent ||
      el.getAttribute("aria-label") ||
      el.getAttribute("title") ||
      el.getAttribute("data-testid") ||
      "";
    return (t + "").replace(/\s+/g, " ").trim();
  }}

  function isMuseSettingsModalOpenInBody(bodyText) {{
    if (!bodyText) return false;
    const hasJpSettings =
      bodyText.includes("アカウントセンター") && bodyText.includes("データコントロール");
    const hasEnSettings =
      /account\s*center/i.test(bodyText) && /data\s*controls?/i.test(bodyText);
    const hasJpUsage =
      bodyText.includes("利用状況") && bodyText.includes("1週間の上限");
    const hasEnUsage =
      /\busage\b/i.test(bodyText) && /weekly\s+limit/i.test(bodyText);
    return hasJpSettings || hasEnSettings || hasJpUsage || hasEnUsage;
  }}

  function findMuseSettingsModal() {{
    const bodyText = document.body ? (document.body.innerText || "") : "";
    if (!isMuseSettingsModalOpenInBody(bodyText)) {{
      return null;
    }}

    const modalKeywords = /アカウントセンター|データコントロール|ログアウト|外観|利用状況|1週間の上限|account\s*center|data\s*controls?|appearance|weekly\s*limit|log\s*out/i;
    const candidates = Array.from(
      document.querySelectorAll("[role='dialog'], [aria-modal='true'], .modal, [data-state='open'], div")
    );

    let best = null;
    let bestArea = Infinity;
    for (const el of candidates) {{
      if (!isVisibleElement(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.width < 320 || r.height < 220) continue;
      const t = el.innerText || "";
      if (!t || t.length > 8000) continue;
      if (isMuseSettingsModalOpenInBody(t) && modalKeywords.test(t)) {{
        const area = r.width * r.height;
        if (area < bestArea) {{
          bestArea = area;
          best = el;
        }}
      }}
    }}
    return best || document.body;
  }}

  function findMuseUsageContainer(modal) {{
    let best = null;
    let bestLen = Infinity;
    const nodes = Array.from(modal.querySelectorAll("section, div, article"));
    for (const node of nodes) {{
      if (!isVisibleElement(node)) continue;
      const t = node.innerText || "";
      if (
        t.length >= 8 &&
        t.length <= 700 &&
        (t.includes("1週間の上限") ||
          t.includes("利用状況") ||
          /weekly\s+limit/i.test(t) ||
          /(\d{{1,2}})月(\d{{1,2}})日にリセット/.test(t))
      ) {{
        if (t.length < bestLen) {{
          bestLen = t.length;
          best = node;
        }}
      }}
    }}
    return best;
  }}

  function dispatchHoverEvents(el) {{
    try {{
      el.dispatchEvent(new PointerEvent("pointerover", {{ bubbles: true }}));
      el.dispatchEvent(new PointerEvent("pointerenter", {{ bubbles: false }}));
    }} catch (_) {{}}
    try {{
      el.dispatchEvent(new MouseEvent("mouseover", {{ bubbles: true }}));
      el.dispatchEvent(new MouseEvent("mouseenter", {{ bubbles: false }}));
    }} catch (_) {{}}
  }}

  // Extract Muse percentage even before hover tooltip appears using 4 strategies:
  // 1) pointer/mouse hover events -> text re-check
  // 2) aria-valuenow / style.width
  // 3) Radix/Tailwind transform: translateX(-XX%) -> 100 - XX
  // 4) progressbar track & fill getBoundingClientRect() width ratio
  function augmentMuseProgressText(baseText) {{
    if (/(\d{{1,3}})\s*%\s*(?:使用済み|使用中|used)/i.test(baseText)) {{
      return {{ text: baseText, hasUsageSection: true, extractedPct: true }};
    }}

    const modal = findMuseSettingsModal();
    if (!modal) {{
      return {{ text: baseText, hasUsageSection: false, extractedPct: false }};
    }}

    const modalText = modal.innerText || baseText;
    const hasUsageSection =
      modalText.includes("利用状況") ||
      modalText.includes("1週間の上限") ||
      /weekly\s+limit/i.test(modalText) ||
      /(\d{{1,2}})月(\d{{1,2}})日にリセット/.test(modalText);

    if (!hasUsageSection) {{
      return {{ text: baseText, hasUsageSection: false, extractedPct: false }};
    }}

    const usageRoot = findMuseUsageContainer(modal) || modal;
    try {{
      usageRoot.scrollIntoView({{ block: "center" }});
    }} catch (_) {{}}

    // Strategy 1: Dispatch hover/pointer events on usage container and bar elements
    dispatchHoverEvents(usageRoot);
    const interactiveBars = Array.from(
      usageRoot.querySelectorAll("[role='progressbar'], progress, [aria-valuenow], [style*='transform'], [style*='width']")
    );
    for (const el of interactiveBars) {{
      if (isVisibleElement(el)) dispatchHoverEvents(el);
    }}

    const refreshedText = document.body ? (document.body.innerText || "") : baseText;
    if (/(\d{{1,3}})\s*%\s*(?:使用済み|使用中|used)/i.test(refreshedText)) {{
      return {{ text: refreshedText, hasUsageSection: true, extractedPct: true }};
    }}

    // Strategy 2: aria-valuenow / <progress value> / inline style.width
    const ariaBars = Array.from(
      usageRoot.querySelectorAll("[role='progressbar'], progress, [aria-valuenow]")
    );
    for (const bar of ariaBars) {{
      if (!isVisibleElement(bar)) continue;
      const raw = bar.getAttribute("aria-valuenow") || bar.getAttribute("value");
      if (raw !== null && raw !== "") {{
        const val = Number(raw);
        if (Number.isFinite(val) && val >= 0 && val <= 100) {{
          return {{
            text: refreshedText + "\n" + Math.round(val) + "% 使用済み",
            hasUsageSection: true,
            extractedPct: true,
          }};
        }}
      }}
    }}

    const styledWidthEls = Array.from(usageRoot.querySelectorAll("[style*='width']"));
    for (const el of styledWidthEls) {{
      if (!isVisibleElement(el)) continue;
      const styleWidth = el.style && el.style.width ? el.style.width.trim() : "";
      const m = styleWidth.match(/^(\d{{1,3}}(?:\.\d+)?)%$/);
      if (m) {{
        const val = Number(m[1]);
        const rect = el.getBoundingClientRect();
        if (Number.isFinite(val) && val >= 0 && val <= 100 && rect.height >= 2 && rect.height <= 24) {{
          const parentH = el.parentElement ? el.parentElement.getBoundingClientRect().height : 999;
          if (val < 100 || parentH <= 24) {{
            return {{
              text: refreshedText + "\n" + Math.round(val) + "% 使用済み",
              hasUsageSection: true,
              extractedPct: true,
            }};
          }}
        }}
      }}
    }}

    // Strategy 3: Radix / Tailwind transform: translateX(-XX%) -> 100 - XX
    const transformEls = Array.from(usageRoot.querySelectorAll("[style*='transform'], [role='progressbar'] > *"));
    for (const el of transformEls) {{
      if (!isVisibleElement(el)) continue;
      const inlineTr = (el.style && el.style.transform) ? el.style.transform : "";
      const txPct = inlineTr.match(/translateX\(\s*-(\d{{1,3}}(?:\.\d+)?)%\s*\)/i);
      if (txPct) {{
        const shift = Number(txPct[1]);
        if (Number.isFinite(shift) && shift >= 0 && shift <= 100) {{
          const pct = Math.max(0, Math.min(100, Math.round(100 - shift)));
          return {{
            text: refreshedText + "\n" + pct + "% 使用済み",
            hasUsageSection: true,
            extractedPct: true,
          }};
        }}
      }}
      const parent = el.parentElement;
      if (parent && isVisibleElement(parent)) {{
        const pr = parent.getBoundingClientRect();
        const er = el.getBoundingClientRect();
        if (pr.width >= 60 && pr.height >= 2 && pr.height <= 24 && er.height <= 24) {{
          const computed = window.getComputedStyle(el).transform || "";
          const mat = computed.match(/matrix\([^,]+,[^,]+,[^,]+,[^,]+,\s*([-\d.]+),/);
          if (mat) {{
            const txPx = Number(mat[1]);
            if (Number.isFinite(txPx) && txPx <= 0 && Math.abs(txPx) <= pr.width + 2) {{
              const pct = Math.max(0, Math.min(100, Math.round(((pr.width + txPx) / pr.width) * 100)));
              return {{
                text: refreshedText + "\n" + pct + "% 使用済み",
                hasUsageSection: true,
                extractedPct: true,
              }};
            }}
          }}
        }}
      }}
    }}

    // Strategy 4: Track & fill bounding box width ratio (handles both width-based and translated fills)
    const barContainers = Array.from(usageRoot.querySelectorAll("div, span, [role='progressbar']"));
    for (const track of barContainers) {{
      if (!isVisibleElement(track)) continue;
      const tr = track.getBoundingClientRect();
      if (tr.width < 60 || tr.height < 3 || tr.height > 20) continue;
      if (track.children.length !== 1) continue;
      const fill = track.children[0];
      if (!isVisibleElement(fill)) continue;
      const fr = fill.getBoundingClientRect();
      if (fr.height < 2 || fr.height > tr.height + 4) continue;
      const visibleFillW = Math.max(0, Math.min(tr.width, Math.min(fr.right, tr.right) - Math.max(fr.left, tr.left)));
      if (visibleFillW <= tr.width + 1) {{
        const pct = Math.max(0, Math.min(100, Math.round((visibleFillW / tr.width) * 100)));
        return {{
          text: refreshedText + "\n" + pct + "% 使用済み",
          hasUsageSection: true,
          extractedPct: true,
        }};
      }}
    }}

    return {{ text: refreshedText, hasUsageSection: true, extractedPct: false }};
  }}

  function hasUsageCandidate(providerId, text) {{
    if (!text || !providerId) return false;
    if (providerId === "gemini") {{
      const heading =
        text.includes("使用量上限") ||
        text.includes("現在の使用量") ||
        /usage\s+limits?/i.test(text);
      const pct = /(\d{{1,3}})\s*%\s*(?:使用中|使用済み|used)/i.test(text);
      return heading && pct;
    }}
    if (providerId === "muse") {{
      const heading =
        text.includes("利用状況") ||
        text.includes("1週間の上限") ||
        /weekly\s+limit|\busage\b/i.test(text);
      const pct = /(\d{{1,3}})\s*%\s*(?:使用済み|使用中|used)/i.test(text);
      return heading && pct;
    }}
    if (providerId === "antigravity") {{
      // Exact sectioned `Settings -> Usage` modal structure only
      const hasGeminiModels = /gemini\s+models/i.test(text);
      const hasLimitRemaining =
        /weekly\s+limit\s+remaining/i.test(text) ||
        /five\s+hour\s+limit\s+remaining/i.test(text);
      const hasPct = /\d{{1,3}}(?:\.\d+)?%/.test(text);
      return hasGeminiModels && hasLimitRemaining && hasPct;
    }}
    return false;
  }}

  function showToast(message, isError, autoHideMs) {{
    if (IS_BACKGROUND) return;
    const existing = document.getElementById("ai-quota-sync-toast");
    if (existing) existing.remove();

    const box = document.createElement("div");
    box.id = "ai-quota-sync-toast";
    Object.assign(box.style, {{
      position: "fixed",
      right: "16px",
      bottom: "16px",
      zIndex: "2147483647",
      background: "rgba(18, 20, 26, 0.96)",
      color: "#f4f4f5",
      border: isError
        ? "1px solid rgba(248, 113, 113, 0.55)"
        : "1px solid rgba(45, 212, 191, 0.55)",
      borderRadius: "10px",
      padding: "10px 14px",
      fontFamily: "system-ui, -apple-system, sans-serif",
      fontSize: "12px",
      display: "flex",
      alignItems: "center",
      gap: "10px",
      boxShadow: "0 8px 24px rgba(0, 0, 0, 0.45)",
    }});

    const label = document.createElement("span");
    label.textContent = message;

    const closeBtn = document.createElement("button");
    closeBtn.textContent = "閉じる";
    Object.assign(closeBtn.style, {{
      background: "rgba(255, 255, 255, 0.1)",
      color: "#f4f4f5",
      border: "1px solid rgba(255, 255, 255, 0.16)",
      borderRadius: "6px",
      padding: "3px 8px",
      fontSize: "11px",
      cursor: "pointer",
    }});
    closeBtn.addEventListener("click", function() {{ box.remove(); }});

    box.appendChild(label);
    box.appendChild(closeBtn);
    if (document.body) {{
      document.body.appendChild(box);
      if (autoHideMs > 0) {{
        window.setTimeout(function() {{
          if (box.parentNode) box.remove();
        }}, autoHideMs);
      }}
    }}
  }}

  function findActiveModal() {{
    const modals = Array.from(
      document.querySelectorAll("[role='dialog'], [aria-modal='true']")
    ).filter(isVisibleElement);
    if (modals.length === 0) return null;
    // Pick the largest centered modal (avoids small side popovers/tooltips)
    modals.sort(function(a, b) {{
      const ra = a.getBoundingClientRect();
      const rb = b.getBoundingClientRect();
      return rb.width * rb.height - ra.width * ra.height;
    }});
    const top = modals[0];
    const r = top.getBoundingClientRect();
    return r.width >= 320 && r.height >= 220 ? top : null;
  }}

  function clickFirstMatching(patterns, root, maxLeftPx, allowGenericClickable) {{
    const scope = root || document;
    const primary = Array.from(
      scope.querySelectorAll("[role='menuitem'], button, a, [role='tab'], [role='button'], [role='option'], li")
    );
    const secondary = allowGenericClickable
      ? Array.from(scope.querySelectorAll("div, span"))
      : [];
    const groups = secondary.length > 0 ? [primary, secondary] : [primary];

    for (const candidates of groups) {{
      for (const pat of patterns) {{
        for (const el of candidates) {{
          if (!isVisibleElement(el) || clickedElements.has(el)) continue;
          if (el.tagName === "DIV" || el.tagName === "SPAN") {{
            if (el.children.length > 3) continue;
          }}
          if (typeof maxLeftPx === "number") {{
            const rect = el.getBoundingClientRect();
            if (rect.left > maxLeftPx) continue;
          }}
          const label = elementText(el);
          if (label && label.length <= 40 && pat.test(label)) {{
            if (safeClick(el)) return true;
          }}
        }}
      }}
    }}
    return false;
  }}

  // Strictly targets the bottom-most button at the bottom-left sidebar (rect.left < 100, rect.top > 75% height)
  // so the `=` menu button below the download icon is chosen first and right-hand panels are never clicked.
  function clickMuseBottomLeftMenuButton() {{
    const minTop = Math.floor(window.innerHeight * 0.75);
    const buttons = [];

    for (const el of Array.from(
      document.querySelectorAll("button, a, [role='button'], [aria-haspopup]")
    )) {{
      if (!isVisibleElement(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.left < 100 && rect.top > minTop && rect.width <= 120 && rect.height <= 80) {{
        buttons.push(el);
      }}
    }}
    if (buttons.length === 0) return false;
    // Sort by rect.bottom descending so the very bottom-most (`=`) button is strictly first
    buttons.sort(function(a, b) {{
      const ra = a.getBoundingClientRect();
      const rb = b.getBoundingClientRect();
      return rb.bottom - ra.bottom;
    }});
    const bottomMost = buttons[0];
    if (!clickedElements.has(bottomMost)) {{
      return safeClick(bottomMost);
    }}
    // Allow one clean retry on the bottom-most trigger if the Radix menu did not open yet
    if (bgTicks <= 3) {{
      return dispatchFullClick(bottomMost);
    }}
    return false;
  }}

  // Generic left sidebar bottom trigger for non-Muse providers (e.g. Antigravity)
  function clickLeftSidebarBottomButton() {{
    const leftLimit = Math.min(260, Math.floor(window.innerWidth * 0.32));
    const minBottom = Math.max(0, window.innerHeight - 170);
    const buttons = [];

    for (const el of Array.from(document.querySelectorAll("button, a, [role='button']"))) {{
      if (!isVisibleElement(el) || clickedElements.has(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.left <= leftLimit && rect.right <= leftLimit + 120 && rect.bottom >= minBottom) {{
        buttons.push(el);
      }}
    }}
    if (buttons.length === 0) return false;
    buttons.sort(function(a, b) {{
      const ra = a.getBoundingClientRect();
      const rb = b.getBoundingClientRect();
      return rb.bottom - ra.bottom;
    }});
    return safeClick(buttons[0]);
  }}

  function tryMinimalBackgroundNavigation(providerId) {{
    if (!IS_BACKGROUND) return;
    bgTicks += 1;
    const leftAreaMaxX = Math.min(300, Math.floor(window.innerWidth * 0.35));

    if (providerId === "antigravity") {{
      const modal = findActiveModal();
      if (modal) {{
        if (clickFirstMatching([/^usage$/i, /^使用量$/, /usage/i], modal)) {{
          reportBgStep("settings_clicked");
          return;
        }}
        reportBgStep("quota_not_found");
        return;
      }}
      // Click `Settings` at the bottom of the left sidebar
      if (clickFirstMatching([/^settings$/i, /^設定$/, /settings/i], document, leftAreaMaxX)) {{
        openedSettings = true;
        reportBgStep("settings_clicked");
        return;
      }}
      if (bgTicks >= 2 && clickLeftSidebarBottomButton()) {{
        openedSettings = true;
        reportBgStep("settings_clicked");
        return;
      }}
      reportBgStep(bgTicks >= 4 ? "settings_not_found" : "chat_loaded");
      return;
    }}

    if (providerId === "muse") {{
      const settingsModal = findMuseSettingsModal();
      if (settingsModal) {{
        const modalText = settingsModal.innerText || "";
        const hasUsage =
          modalText.includes("利用状況") ||
          modalText.includes("1週間の上限") ||
          /weekly\s+limit/i.test(modalText) ||
          /(\d{{1,2}})月(\d{{1,2}})日にリセット/.test(modalText);

        if (hasUsage) {{
          reportBgStep("muse_pct_not_found");
          return;
        }}
        if (!openedGeneral && clickFirstMatching([/^一般$/, /^general$/i], settingsModal)) {{
          openedGeneral = true;
          reportBgStep("general_clicked");
          return;
        }}
        if (clickFirstMatching([/利用状況|usage|1週間の上限|weekly\s*limit/i], settingsModal)) {{
          reportBgStep("settings_clicked");
          return;
        }}
        reportBgStep("muse_usage_section_not_found");
        return;
      }}

      // Settings modal is NOT open yet: look for an exact/prefix "設定" / "Settings" item in the popup menu
      const popupMaxX = Math.floor(window.innerWidth * 0.55);
      if (
        clickFirstMatching(
          [/^設定(?:\s|$)/, /^settings(?:\s|$)/i, /^環境設定(?:\s|$)/],
          document,
          popupMaxX,
          true
        )
      ) {{
        openedSettings = true;
        reportBgStep("settings_clicked");
        return;
      }}
      // Otherwise trigger the bottom-most left sidebar `=` button using Radix-compatible pointer events
      if (clickMuseBottomLeftMenuButton()) {{
        openedMenu = true;
        reportBgStep("menu_clicked");
        return;
      }}

      if (openedSettings) {{
        reportBgStep("muse_modal_not_open");
      }} else if (openedMenu) {{
        reportBgStep(bgTicks >= 4 ? "muse_modal_not_open" : "menu_clicked");
      }} else {{
        reportBgStep(bgTicks >= 4 ? "muse_menu_not_found" : "chat_loaded");
      }}
      return;
    }}

    if (providerId === "gemini") {{
      if (clickFirstMatching([/使用量上限|usage\s*limits?/i])) {{
        reportBgStep("settings_clicked");
        return;
      }}
      if (clickFirstMatching([/設定とヘルプ|settings\s*(&|and)\s*help|^設定$|^settings$/i], document, leftAreaMaxX)) {{
        openedSettings = true;
        reportBgStep("settings_clicked");
        return;
      }}
      if (!openedMenu && clickFirstMatching([/メインメニュー|main\s*menu|メニュー|menu/i], document, leftAreaMaxX)) {{
        openedMenu = true;
        reportBgStep("menu_clicked");
        return;
      }}
      reportBgStep(bgTicks >= 4 ? "usage_not_found" : "chat_loaded");
    }}
  }}

  function inspectDom() {{
    if (submitting) return;
    if (!IS_BACKGROUND && document.visibilityState !== "visible") return;
    const providerId = detectProviderFromHost();
    if (!providerId) return;

    let text = document.body ? (document.body.innerText || "") : "";
    let museDiag = null;
    if (providerId === "muse") {{
      museDiag = augmentMuseProgressText(text);
      text = museDiag.text;
    }}

    if (!hasUsageCandidate(providerId, text)) {{
      lastSubmittedSignature = "";
      if (IS_BACKGROUND) {{
        if (providerId === "muse" && museDiag && museDiag.hasUsageSection && !museDiag.extractedPct) {{
          reportBgStep("muse_pct_not_found");
        }} else {{
          tryMinimalBackgroundNavigation(providerId);
        }}
      }}
      return;
    }}

    const sig = providerId + ":" + text.slice(0, 2000).replace(/\s+/g, " ");
    if (sig === lastSubmittedSignature) return;

    const invoke = window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke;
    if (typeof invoke !== "function") return;

    submitting = true;
    invoke("submit_webview_snapshot", {{
      providerId: providerId,
      rawText: text.slice(0, 32768),
    }})
      .then(function() {{
        lastSubmittedSignature = sig;
        showToast("AI Quota Widget に使用量を反映しました", false, 7000);
      }})
      .catch(function() {{
        if (IS_BACKGROUND) {{
          reportBgStep("quota_not_found");
        }}
      }})
      .finally(function() {{
        submitting = false;
      }});
  }}

  function randomMs(minMs, maxMs) {{
    const span = Math.max(1, maxMs - minMs + 1);
    const rnd = new Uint32Array(1);
    if (window.crypto && typeof window.crypto.getRandomValues === "function") {{
      window.crypto.getRandomValues(rnd);
      return minMs + Math.floor((rnd[0] / 0x100000000) * span);
    }}
    return minMs + Math.floor(Math.random() * span);
  }}

  function scheduleInspect() {{
    if (debounceTimer) return;
    const delay = IS_BACKGROUND ? randomMs(600, 1400) : 500;
    debounceTimer = window.setTimeout(function() {{
      debounceTimer = null;
      inspectDom();
    }}, delay);
  }}

  function boot() {{
    if (!document.body) {{
      window.addEventListener("DOMContentLoaded", boot, {{ once: true }});
      return;
    }}
    const observer = new MutationObserver(scheduleInspect);
    observer.observe(document.body, {{ childList: true, subtree: true, characterData: true }});
    window.addEventListener("click", scheduleInspect, {{ passive: true }});
    document.addEventListener("visibilitychange", function() {{
      if (document.visibilityState === "visible") scheduleInspect();
    }});

    if (IS_BACKGROUND) {{
      // Organic non-periodic timing: 1.3-3.4s initial pause, then 0.6-2.0s randomized step cadence
      let steps = 0;
      const runBgStep = function() {{
        steps += 1;
        inspectDom();
        if (steps < 16) {{
          window.setTimeout(runBgStep, randomMs(600, 2000));
        }}
      }};
      window.setTimeout(runBgStep, randomMs(1300, 3400));
    }} else {{
      scheduleInspect();
    }}
  }}

  boot();
}})();"##,
        bg_flag = bg_flag
    )
}

/// Opens (or reuses) the interactive isolated `sync-webview` window for an allowlisted provider.
/// Must ONLY be called from an `async` Tauri command / worker thread so Windows WebView2
/// never deadlocks against the main UI message loop.
pub fn open_provider_sync_window(
    app: &AppHandle,
    spec: &WebViewSyncSpec,
    coordinator: &Arc<BgSyncCoordinator>,
) -> Result<(), String> {
    let url = Url::parse(spec.target_url).map_err(|e| format!("invalid sync URL: {}", e))?;
    validate_sync_webview_origin(spec.provider_id, &url)?;

    let base_title = format!("AI Quota Widget - {} Sync", spec.display_name);

    if let Some(bg) = app.get_webview_window(BG_SYNC_WEBVIEW_LABEL) {
        let _ = bg.close();
    }

    if let Some(existing) = app.get_webview_window(SYNC_WEBVIEW_LABEL) {
        coordinator.set_manual_open(true);
        let _ = existing.set_title(&format!("{} (Loading...)", base_title));
        let _ = existing.navigate(url);
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    let script = build_spa_observer_script(false);
    let title_for_load = base_title.clone();
    let app_for_new_win = app.clone();

    let win = WebviewWindowBuilder::new(app, SYNC_WEBVIEW_LABEL, WebviewUrl::External(url))
        .title(format!("{} (Loading...)", base_title))
        .inner_size(1100.0, 760.0)
        .center()
        .resizable(true)
        .user_agent(standard_desktop_user_agent())
        .initialization_script(&script)
        .on_navigation(is_navigation_allowed)
        .on_new_window(move |new_url, _features| {
            if is_navigation_allowed(&new_url) {
                if let Some(win) = app_for_new_win.get_webview_window(SYNC_WEBVIEW_LABEL) {
                    let _ = win.navigate(new_url);
                }
            }
            NewWindowResponse::Deny
        })
        .on_page_load(move |win, payload| match payload.event() {
            PageLoadEvent::Started => {
                let host = payload.url().host_str().unwrap_or("");
                let _ = win.set_title(&format!("{} (Loading {}...)", title_for_load, host));
            }
            PageLoadEvent::Finished => {
                let host = payload.url().host_str().unwrap_or("");
                if host == "gemini.google.com"
                    || host == "muse.ai"
                    || host.ends_with(".muse.ai")
                    || host == "antigravity.google.com"
                    || host.ends_with(".antigravity.google.com")
                {
                    let _ = win.set_title(&format!(
                        "{} - 使用量画面を開くと自動反映",
                        title_for_load
                    ));
                } else if !host.is_empty() {
                    let _ = win.set_title(&format!("{} ({})", title_for_load, host));
                } else {
                    let _ = win.set_title(&title_for_load);
                }
            }
        })
        .build()
        .map_err(|e| format!("failed to open sync WebView: {}", e))?;

    coordinator.set_manual_open(true);
    let coord_for_events = Arc::clone(coordinator);
    win.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
        ) {
            coord_for_events.set_manual_open(false);
        }
    });

    Ok(())
}

/// Runs a single silent background WebView sync in a hidden (`visible(false)`) desktop-sized window.
/// Always closes the window immediately on snapshot receipt, auth redirect, or timeout.
pub async fn run_background_sync_once(
    app: AppHandle,
    spec: WebViewSyncSpec,
    coordinator: Arc<BgSyncCoordinator>,
    timeout: Duration,
    force_close_manual: bool,
) -> BgSyncOutcome {
    if force_close_manual {
        if let Some(manual) = app.get_webview_window(SYNC_WEBVIEW_LABEL) {
            let _ = manual.close();
        }
        coordinator.set_manual_open(false);
    } else if coordinator.is_manual_window_actively_open(&app) {
        return BgSyncOutcome::SkippedManualOpen;
    }

    let Some(rx) = coordinator.try_begin(spec.provider_id) else {
        return BgSyncOutcome::SkippedBusy;
    };

    let url = match Url::parse(spec.background_url) {
        Ok(u) if validate_sync_webview_origin(spec.provider_id, &u).is_ok() => u,
        _ => {
            coordinator.end(spec.provider_id);
            return BgSyncOutcome::Failed("invalid background target URL".to_string());
        }
    };

    let app_for_build = app.clone();
    let app_for_new_win = app.clone();
    let coord_for_load = Arc::clone(&coordinator);
    let coord_for_title = Arc::clone(&coordinator);
    let pid_for_load = spec.provider_id.to_string();
    let pid_for_title = spec.provider_id.to_string();

    let build_res = tokio::task::spawn_blocking(move || {
        if let Some(stale) = app_for_build.get_webview_window(BG_SYNC_WEBVIEW_LABEL) {
            let _ = stale.close();
        }
        let script = build_spa_observer_script(true);

        WebviewWindowBuilder::new(&app_for_build, BG_SYNC_WEBVIEW_LABEL, WebviewUrl::External(url))
            .title("AI Quota Widget Background Sync")
            .inner_size(1100.0, 760.0)
            .visible(false)
            .skip_taskbar(true)
            .user_agent(standard_desktop_user_agent())
            .initialization_script(&script)
            .on_navigation(is_navigation_allowed)
            .on_new_window(move |new_url, _features| {
                if is_navigation_allowed(&new_url) {
                    if let Some(win) = app_for_new_win.get_webview_window(BG_SYNC_WEBVIEW_LABEL) {
                        let _ = win.navigate(new_url);
                    }
                }
                NewWindowResponse::Deny
            })
            .on_document_title_changed(move |_win, title| {
                if let Some(step_desc) = parse_diagnostic_step_from_title(&title) {
                    coord_for_title.record_step(&pid_for_title, step_desc);
                }
            })
            .on_page_load(move |win, payload| {
                if matches!(payload.event(), PageLoadEvent::Started | PageLoadEvent::Finished)
                    && is_auth_redirect_url(payload.url())
                {
                    coord_for_load.record_step(&pid_for_load, "ログイン画面へリダイレクト");
                    coord_for_load.notify(&pid_for_load, BgSyncEvent::AuthRequired);
                    let _ = win.close();
                } else if matches!(payload.event(), PageLoadEvent::Finished) {
                    coord_for_load.record_step(&pid_for_load, "ページ表示完了 (使用量要素を探索中)");
                }
            })
            .build()
            .map_err(|e| format!("failed to build background sync WebView: {}", e))
    })
    .await;

    if let Err(e) = build_res {
        coordinator.end(spec.provider_id);
        return BgSyncOutcome::Failed(e.to_string());
    }
    if let Ok(Err(e)) = build_res {
        coordinator.end(spec.provider_id);
        return BgSyncOutcome::Failed(e);
    }

    let outcome = coordinator
        .await_outcome(spec.provider_id, rx, timeout)
        .await;

    if let Some(bg) = app.get_webview_window(BG_SYNC_WEBVIEW_LABEL) {
        let _ = bg.close();
    }
    coordinator.end(spec.provider_id);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strict_https_allowlist_for_ipc() {
        assert!(validate_sync_webview_origin(
            "gemini",
            &Url::parse("https://gemini.google.com/usage").unwrap()
        )
        .is_ok());
        assert!(validate_sync_webview_origin(
            "muse",
            &Url::parse("https://muse.ai/usage").unwrap()
        )
        .is_ok());
        assert!(validate_sync_webview_origin(
            "muse",
            &Url::parse("https://app.muse.ai/settings").unwrap()
        )
        .is_ok());
        assert!(validate_sync_webview_origin(
            "antigravity",
            &Url::parse("https://antigravity.google.com/remote").unwrap()
        )
        .is_ok());
        assert!(validate_sync_webview_origin(
            "antigravity",
            &Url::parse("https://sub.antigravity.google.com/remote").unwrap()
        )
        .is_ok());

        assert!(validate_sync_webview_origin(
            "gemini",
            &Url::parse("https://accounts.google.com/v3/signin").unwrap()
        )
        .is_err());
        assert!(validate_sync_webview_origin(
            "antigravity",
            &Url::parse("http://antigravity.google.com/remote").unwrap()
        )
        .is_err());
        assert!(validate_sync_webview_origin(
            "antigravity",
            &Url::parse("https://evil-antigravity.google.com/remote").unwrap()
        )
        .is_err());
        assert!(validate_sync_webview_origin(
            "muse",
            &Url::parse("https://evil-muse.ai/").unwrap()
        )
        .is_err());
    }

    #[test]
    fn detects_auth_redirect_urls_accurately() {
        assert!(is_auth_redirect_url(
            &Url::parse("https://accounts.google.com/v3/signin").unwrap()
        ));
        assert!(is_auth_redirect_url(
            &Url::parse("https://muse.ai/login?next=/usage").unwrap()
        ));
        assert!(!is_auth_redirect_url(
            &Url::parse("https://gemini.google.com/usage").unwrap()
        ));
        assert!(!is_auth_redirect_url(
            &Url::parse("https://antigravity.google.com/remote").unwrap()
        ));
    }

    #[test]
    fn parses_allowlisted_diagnostic_step_codes_only() {
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:settings_not_found]"),
            Some("設定ボタンが見つかりませんでした")
        );
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:muse_menu_not_found]"),
            Some("メニュー未検出")
        );
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:muse_modal_not_open]"),
            Some("設定モーダル未展開")
        );
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:muse_usage_section_not_found]"),
            Some("利用状況セクション未検出")
        );
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:muse_pct_not_found]"),
            Some("利用状況のパーセント未取得")
        );
        assert_eq!(
            parse_diagnostic_step_from_title("[aqw-step:arbitrary_secret_token]"),
            None
        );
    }

    #[tokio::test]
    async fn bg_sync_coordinator_handles_success_auth_and_timeout_with_step() {
        let coord = BgSyncCoordinator::new();

        let rx1 = coord.try_begin("gemini").expect("should begin");
        assert!(coord.try_begin("muse").is_none());
        coord.notify("gemini", BgSyncEvent::Succeeded);
        let out1 = coord
            .await_outcome("gemini", rx1, Duration::from_secs(2))
            .await;
        assert_eq!(out1, BgSyncOutcome::Succeeded);
        coord.end("gemini");

        let rx2 = coord.try_begin("muse").expect("should begin");
        coord.notify("muse", BgSyncEvent::AuthRequired);
        let out2 = coord
            .await_outcome("muse", rx2, Duration::from_secs(2))
            .await;
        assert_eq!(out2, BgSyncOutcome::AuthRequired);
        coord.end("muse");

        let rx3 = coord.try_begin("muse").expect("should begin");
        coord.record_step("muse", "設定ボタンが見つかりませんでした");
        let out3 = coord
            .await_outcome("muse", rx3, Duration::from_millis(30))
            .await;
        assert_eq!(
            out3,
            BgSyncOutcome::TimedOut {
                last_step: Some("設定ボタンが見つかりませんでした".to_string())
            }
        );
        coord.end("muse");
    }
}
