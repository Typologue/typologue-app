#!/usr/bin/env python3
"""Capture canonical latest-version UI screenshots into docs/screenshots/ from packaged browser archives.

Every headless browser verification run overwrites the same canonical filenames in
docs/screenshots/ so each release keeps one up-to-date screenshot per screen.
"""

import argparse
import base64
import http.server
import json
import os
import shutil
import socketserver
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from contextlib import ExitStack
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
APP = REPO / "app"
TOOLS = APP / "artifacts/browser-test-tools"
DEFAULT_OUT = REPO / "docs/content/screenshots"

sys.path[:0] = [str(APP / "scripts")]
from smoke_linux import Browser, available_port, flutter_click, scroll_overview_to_end, tab_to, wait_for

# Localized Chinese UI labels (ASCII-escaped to keep source strictly ASCII-only).
ZH_PRACTICE = "\u7ec3\u4e60"
ZH_DISCOVER = "\u53d1\u73b0"
ZH_FAVORITES = "\u6536\u85cf"
ZH_RESOURCES = "\u8d44\u6e90"
ZH_SETTINGS = "\u8bbe\u7f6e"
ZH_FOCUS = "\u4e13\u6ce8\u6a21\u5f0f"
ZH_BEGIN = "\u5f00\u59cb\u7ec3\u4e60"
ZH_CONTINUE = "\u7ee7\u7eed\u7ec3\u4e60"
ZH_IMPORT = "\u5bfc\u5165\u6587\u672c"
ZH_MISTAKES = "\u9519\u8bcd"
ZH_REVIEW = "\u56de\u987e"
ZH_WORD_TAB = "\u5355\u8bcd"
ZH_GRAMMAR_TAB = "\u8bed\u6cd5"
ZH_ELEMENTS = "\u8bed\u8a00\u8981\u7d20"
ZH_VIEW_WORD = "\u67e5\u770b\u5355\u8bcd"
ZH_STORAGE_DETAIL = "\u67e5\u770b\u5b58\u50a8\u660e\u7ec6"
ZH_SELECT_PORTION = "\u9009\u62e9\u5b66\u4e60\u7247\u6bb5"
ZH_SYSTEM_THEME = "\u8ddf\u968f\u7cfb\u7edf"
ZH_DARK_THEME = "\u6df1\u8272"
ZH_TEA_TITLE = "\u304a\u8336\u3092\u304f\u3060\u3055\u3044"
ZH_CAT_OFFICE = "\u732b\u306e\u4e8b\u52d9\u6240"
ZH_EN_LANG = "\u82f1\u8bed"
ZH_JA_LANG = "\u65e5\u8bed"
ZH_ANALYSIS_SETTINGS = "\u8bfe\u6587\u89e3\u8bfb"
ZH_API_PROFILES = "\u8fdc\u7aef API \u914d\u7f6e"
ZH_MODEL_ROUTING = "\u6a21\u578b\u8def\u7531"
ZH_TEST_CONN = "\u6d4b\u8bd5\u8fde\u63a5"
ZH_TEST_OK = "\u8fde\u63a5\u4e0e\u7ed3\u6784\u5316\u8f93\u51fa\u6821\u9a8c\u901a\u8fc7"
ZH_ROUTING_LINK = "\u6309\u573a\u666f\u5206\u914d\u6a21\u578b"
ZH_BACK = "\u8fd4\u56de"
ZH_OPENAI_NAME = "OpenAI \u4e3b\u529b"
ZH_CLAUDE_NAME = "Claude \u8ba2\u9605"


class _MockOpenAIHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt: str, *args: object) -> None:
        pass

    def _send_json(self, code: int, payload: dict) -> None:
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self) -> None:
        if self.path.rstrip("/").endswith("/models"):
            self._send_json(
                200,
                {
                    "data": [
                        {"id": "gpt-5.4-mini"},
                        {"id": "gpt-5.4"},
                        {"id": "gpt-5.4-nano"},
                    ]
                },
            )
            return
        self._send_json(404, {"error": "not found"})

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length).decode("utf-8"))
        rf = body.get("response_format", {})
        schema_name = (rf.get("json_schema") or {}).get("name", "")
        if schema_name == "connection_probe":
            content = json.dumps({"ok": True})
        elif schema_name == "word_spelling":
            content = json.dumps(
                {
                    "reading": "\u3044\u3089\u3063\u3057\u3083\u3044\u307e\u305b",
                    "romaji": "irasshaimase",
                    "pronunciation": "i-ra-s-sha-i-ma-se",
                    "keys": ["irasshaimase"],
                    "gloss": "\u6b22\u8fce\u5149\u4e34",
                }
            )
        else:
            content = json.dumps({"ok": True})
        self._send_json(
            200,
            {
                "id": "chatcmpl-docs",
                "choices": [
                    {
                        "index": 0,
                        "message": {"role": "assistant", "content": content},
                        "finish_reason": "stop",
                    }
                ],
            },
        )


class _ThreadingHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


def start_mock_llm_server(stack: ExitStack) -> str:
    srv = _ThreadingHTTPServer(("127.0.0.1", 0), _MockOpenAIHandler)
    port = srv.server_address[1]
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    stack.callback(srv.shutdown)
    return f"http://127.0.0.1:{port}/v1"


def seed_sample_llm_config(browser: Browser, mock_base_url: str) -> None:
    browser.run(
        """
        const baseUrl = arguments[0];
        const openaiName = arguments[1];
        const claudeName = arguments[2];
        window.__llmSeeded = false;
        (async () => {
            const p1 = await window.__TAURI__.core.invoke('engine', {
                request: {
                    operation: 'saveRemoteProviderProfile',
                    payload: {
                        profile: {
                            name: openaiName,
                            protocol: 'openai_compatible',
                            authMode: 'api_key',
                            baseUrl,
                            defaultModel: 'gpt-5.4-mini',
                            models: ['gpt-5.4-mini', 'gpt-5.4', 'gpt-5.4-nano'],
                            reasoningControl: 'off',
                            timeoutMs: 20000,
                            maxOutputTokens: 512,
                            enabled: true,
                            oauthConfig: null
                        },
                        apiKey: 'sk-demo-key-987654'
                    }
                }
            });
            const p2 = await window.__TAURI__.core.invoke('engine', {
                request: {
                    operation: 'saveRemoteProviderProfile',
                    payload: {
                        profile: {
                            name: claudeName,
                            protocol: 'anthropic',
                            authMode: 'subscription_oauth',
                            baseUrl: 'https://api.anthropic.com/v1',
                            defaultModel: 'claude-sonnet-4-6',
                            models: ['claude-sonnet-4-6', 'claude-haiku-4-5'],
                            reasoningControl: 'minimal',
                            timeoutMs: 25000,
                            maxOutputTokens: 1024,
                            enabled: true,
                            oauthConfig: {
                                clientId: 'typologue-desktop',
                                authorizeUrl: 'https://console.anthropic.com/oauth/authorize',
                                tokenUrl: 'https://console.anthropic.com/oauth/token',
                                deviceCodeUrl: null,
                                scopes: ['messages:write']
                            }
                        }
                    }
                }
            });
            await window.__TAURI__.core.invoke('engine', {
                request: {
                    operation: 'saveTaskModelRoutes',
                    payload: {
                        fallbackToLocal: true,
                        routes: {
                            sentenceTranslation: {kind: 'remote', profileId: p1.id, model: 'gpt-5.4-mini', reasoningControl: 'off'},
                            articleSummary: {kind: 'remote', profileId: p2.id, model: 'claude-sonnet-4-6', reasoningControl: 'minimal'},
                            contextualAnalysis: {kind: 'remote', profileId: p1.id, model: 'gpt-5.4-mini'},
                            segmentationTokenization: {kind: 'local', localMode: 'local_rules'},
                            wordSpelling: {kind: 'remote', profileId: p1.id, model: 'gpt-5.4-mini', reasoningControl: 'off'}
                        }
                    }
                }
            });
            window.__llmSeeded = true;
        })();
        """,
        mock_base_url,
        ZH_OPENAI_NAME,
        ZH_CLAUDE_NAME,
    )
    wait_for(lambda: browser.run("return window.__llmSeeded === true;"), "seed llm profiles")


def save_shot(browser: Browser, out_dir: Path, name: str, captured: list[str]) -> None:
    raw = browser.remote("GET", "/screenshot")
    (out_dir / f"{name}.png").write_bytes(base64.b64decode(raw))
    captured.append(f"{name}.png")


def launch_archive(
    stack: ExitStack,
    tar_path: Path,
    frontend: str,
    work_dir: Path,
    pack_from_tar: Path | None = None,
    pack_dir: Path | None = None,
) -> Browser:
    pkg_dir = work_dir / f"pkg-{frontend}"
    pkg_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(tar_path) as tf:
        tf.extractall(pkg_dir)
    if pack_from_tar is not None:
        dest_pack_dir = pkg_dir / "pack"
        if dest_pack_dir.exists():
            shutil.rmtree(dest_pack_dir)
        with tarfile.open(pack_from_tar) as ptf:
            members = [m for m in ptf.getmembers() if m.name == "./pack" or m.name.startswith("./pack/") or m.name == "pack" or m.name.startswith("pack/")]
            ptf.extractall(pkg_dir, members=members)
    data_dir = work_dir / f"data-{frontend}"
    data_dir.mkdir(parents=True, exist_ok=True)
    cmd = ["node", str(pkg_dir / "launch.mjs"), "--port", "0", "--data-dir", str(data_dir)]
    if pack_dir is not None:
        cmd.extend(["--pack", str(pack_dir.resolve())])
    proc = subprocess.Popen(
        cmd,
        cwd=work_dir,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    stack.callback(lambda p=proc: (p.terminate(), p.wait(timeout=10)))
    url = None
    for _ in range(120):
        line = proc.stdout.readline()
        if not line:
            break
        if line.startswith("Open "):
            url = line.strip().split("Open ", 1)[1]
            break
    assert url, f"{frontend}: launch.mjs did not print Open URL"

    dport = available_port()
    dlog = open(work_dir / f"drv-{frontend}.log", "w")
    stack.callback(dlog.close)
    drv = subprocess.Popen(
        [str(TOOLS / "chromedriver/chromedriver-linux64/chromedriver"), f"--port={dport}"],
        stdout=dlog,
        stderr=dlog,
    )
    stack.callback(lambda p=drv: (p.terminate(), p.wait(timeout=10)))
    browser = Browser(dport)
    wait_for(lambda: browser.request("GET", "/status")["ready"], "ChromeDriver")
    browser.session = browser.request(
        "POST",
        "/session",
        {
            "capabilities": {
                "alwaysMatch": {
                    "browserName": "chrome",
                    "goog:chromeOptions": {
                        "binary": str(TOOLS / "chrome/chrome-linux64/chrome"),
                        "args": ["--headless=new", "--disable-dev-shm-usage", "--no-sandbox"],
                    },
                }
            }
        },
    )["sessionId"]
    stack.callback(browser.close)
    browser.size(1320, 900)
    browser.remote("POST", "/url", {"url": url})
    wait_for(lambda: browser.run("return !!window.__TAURI__?.core && !location.hash;"), "bridge")
    return browser


def web_nav(wb: Browser, label: str) -> None:
    wb.run(
        """
        const label = arguments[0];
        const btn = [...document.querySelectorAll('nav button')].find(
            n => (n.textContent || '').trim().includes(label)
        );
        if (btn) btn.click();
        """,
        label,
    )
    time.sleep(0.45)


def web_click_text(wb: Browser, text: str, selector: str = "button, [role='tab']") -> bool:
    ok = wb.run(
        """
        const text = arguments[0];
        const sel = arguments[1];
        const btn = [...document.querySelectorAll(sel)].find(
            n => !n.closest('nav') && (n.textContent || '').trim().includes(text) && n.offsetParent !== null
        );
        if (btn) { btn.click(); return true; }
        return false;
        """,
        text,
        selector,
    )
    time.sleep(0.45)
    return bool(ok)


def capture_web(wb: Browser, out_dir: Path, captured: list[str], mock_base_url: str) -> None:
    wait_for(lambda: wb.run('return !!document.querySelector(\'[data-action="nav-practice"]\');'), "web nav")
    time.sleep(0.4)

    # 1. Complete irodori-greetings with 1 deliberate typo so Review + Mistakes both have real data.
    wb.click('[data-lesson="irodori-greetings"]')
    time.sleep(0.5)
    wb.click('[data-action="start"]')
    time.sleep(0.5)
    wb.keys("xohayougozaimasukonnichiwa")
    time.sleep(0.85)
    save_shot(wb, out_dir, "web-review-passage-wide", captured)

    if web_click_text(wb, ZH_WORD_TAB):
        save_shot(wb, out_dir, "web-review-vocab-wide", captured)
    if web_click_text(wb, ZH_GRAMMAR_TAB):
        save_shot(wb, out_dir, "web-review-grammar-wide", captured)
    if web_click_text(wb, ZH_ELEMENTS):
        time.sleep(0.25)
        save_shot(wb, out_dir, "web-elements-list-wide", captured)

    # 2. Discover wide
    web_nav(wb, ZH_DISCOVER)
    save_shot(wb, out_dir, "web-discover-wide", captured)

    # 3. Import editor wide
    if web_click_text(wb, ZH_IMPORT):
        save_shot(wb, out_dir, "web-import-wide", captured)

    # 4. Portion preview (long work) wide & portrait from Practice long-work button
    web_nav(wb, ZH_PRACTICE)
    wb.run(
        """
        const btn = document.querySelector('[data-work]');
        if (btn) { btn.scrollIntoView({block: 'center'}); btn.click(); }
        """
    )
    time.sleep(0.75)
    if wb.run("return !!document.querySelector('[data-action=\"begin-portion\"]') || document.body.innerText.includes(arguments[0]);", ZH_SELECT_PORTION):
        save_shot(wb, out_dir, "web-portion-soseki-wide", captured)
        wb.size(390, 844)
        time.sleep(0.45)
        save_shot(wb, out_dir, "web-portion-soseki-portrait", captured)
        wb.size(1320, 900)
        time.sleep(0.3)

    # 5. Overview (tea dialogue) wide & portrait
    web_nav(wb, ZH_PRACTICE)
    wb.click('[data-lesson="japanese-cafe-tea"]')
    time.sleep(0.55)
    save_shot(wb, out_dir, "web-overview-tea-wide", captured)
    wb.size(390, 844)
    time.sleep(0.4)
    save_shot(wb, out_dir, "web-overview-tea-portrait", captured)
    wb.size(1320, 900)
    time.sleep(0.3)

    # 6. Standard Study with live lenient romaji hint + Focus Mode + Word Detail + Favorite
    wb.click('[data-action="start"]')
    time.sleep(0.6)
    wb.keys("iraltusy")
    time.sleep(0.35)
    save_shot(wb, out_dir, "web-study-tea-lenient-wide", captured)

    # 7. Focus Mode wide & portrait (directly from active Study)
    if web_click_text(wb, ZH_FOCUS):
        time.sleep(0.3)
        save_shot(wb, out_dir, "web-focus-tea-wide", captured)
        wb.size(390, 844)
        time.sleep(0.4)
        save_shot(wb, out_dir, "web-focus-tea-portrait", captured)
        wb.keys("\uE00C")
        time.sleep(0.4)
        wb.size(1320, 900)
        time.sleep(0.35)

    # Word Detail + Favorite save
    if web_click_text(wb, ZH_VIEW_WORD):
        time.sleep(0.3)
        save_shot(wb, out_dir, "web-word-detail-wide", captured)
        web_click_text(wb, ZH_FAVORITES)
        time.sleep(0.25)
        wb.run('const b = document.querySelector(\'[data-action="back"]\'); if (b) b.click();')
        time.sleep(0.45)

    # 8. My Practice wide (now shows In Progress + Completed + Available!)
    web_nav(wb, ZH_PRACTICE)
    save_shot(wb, out_dir, "web-practice-wide", captured)

    # 9. Mistake Words wide
    if web_click_text(wb, ZH_MISTAKES):
        time.sleep(0.3)
        save_shot(wb, out_dir, "web-mistakes-wide", captured)

    # 10. Personal Favorites wide (shows saved word!)
    web_nav(wb, ZH_FAVORITES)
    time.sleep(0.25)
    save_shot(wb, out_dir, "web-personal-favorites-wide", captured)

    # 11. Resources + Storage wide & portrait
    web_nav(wb, ZH_RESOURCES)
    time.sleep(0.35)
    save_shot(wb, out_dir, "web-resources-wide", captured)
    if web_click_text(wb, ZH_STORAGE_DETAIL):
        time.sleep(0.35)
        save_shot(wb, out_dir, "web-storage-wide", captured)
        wb.size(390, 844)
        time.sleep(0.4)
        save_shot(wb, out_dir, "web-storage-portrait", captured)
        wb.size(1320, 900)
        time.sleep(0.3)

    # 12. Settings Light & Dark + Dark Study
    web_nav(wb, ZH_SETTINGS)
    save_shot(wb, out_dir, "web-settings-wide", captured)
    wb.run(
        """
        const sel = [...document.querySelectorAll('select')].find(
            s => [...s.options].some(o => o.value === 'dark')
        );
        if (sel) { sel.value = 'dark'; sel.dispatchEvent(new Event('change', {bubbles: true})); }
        """
    )
    time.sleep(0.45)
    save_shot(wb, out_dir, "web-settings-dark-wide", captured)
    web_nav(wb, ZH_PRACTICE)
    if web_click_text(wb, ZH_CONTINUE):
        time.sleep(0.35)
        save_shot(wb, out_dir, "web-study-tea-dark-wide", captured)

    # Switch back to light + Remote LLM Settings, Profiles, Editor, and Model Routing
    web_nav(wb, ZH_SETTINGS)
    wb.run(
        """
        const sel = [...document.querySelectorAll('select')].find(
            s => [...s.options].some(o => o.value === 'light')
        );
        if (sel) { sel.value = 'light'; sel.dispatchEvent(new Event('change', {bubbles: true})); }
        """
    )
    time.sleep(0.35)
    seed_sample_llm_config(wb, mock_base_url)
    if web_click_text(wb, ZH_ANALYSIS_SETTINGS):
        time.sleep(0.55)
        save_shot(wb, out_dir, "web-analysis-settings-wide", captured)
        if web_click_text(wb, ZH_API_PROFILES):
            time.sleep(0.5)
            save_shot(wb, out_dir, "web-api-profiles-wide", captured)
            wb.run(
                """
                const target = arguments[0];
                const row = [...document.querySelectorAll('[data-llm-action="edit-profile"]')].find(
                    n => (n.textContent || '').includes(target)
                );
                if (row) row.click();
                """,
                ZH_OPENAI_NAME,
            )
            time.sleep(0.45)
            if web_click_text(wb, ZH_TEST_CONN):
                wait_for(lambda: ZH_TEST_OK in wb.run("return document.body.innerText;"), "web llm test ok")
                time.sleep(0.25)
            save_shot(wb, out_dir, "web-api-profile-editor-wide", captured)
            wb.size(390, 844)
            time.sleep(0.45)
            save_shot(wb, out_dir, "web-api-profile-editor-portrait", captured)
            wb.size(1320, 900)
            time.sleep(0.35)
            wb.run('const b = document.querySelector(\'[data-action="llm-editor-back"]\'); if (b) b.click();')
            time.sleep(0.4)
            if web_click_text(wb, ZH_ROUTING_LINK):
                time.sleep(0.5)
                save_shot(wb, out_dir, "web-model-routing-wide", captured)
                wb.size(390, 844)
                time.sleep(0.45)
                save_shot(wb, out_dir, "web-model-routing-portrait", captured)
                wb.size(1320, 900)
                time.sleep(0.35)

    # English portrait Study
    web_nav(wb, ZH_SETTINGS)
    wb.run('const b = document.querySelector(\'[data-action="open-language-picker"], .language-picker-trigger\'); if (b) b.click();')
    time.sleep(0.4)
    wb.run(
        """
        const lang = arguments[0];
        const opt = [...document.querySelectorAll('dialog button')].find(n => (n.textContent || '').trim().includes(lang));
        if (opt) opt.click();
        """,
        ZH_EN_LANG,
    )
    time.sleep(0.45)
    web_nav(wb, ZH_PRACTICE)
    wb.size(390, 844)
    time.sleep(0.35)
    wb.run('const b = document.querySelector(\'[data-lesson]\'); if (b) b.click();')
    time.sleep(0.55)
    wb.run('const b = document.querySelector(\'[data-action="start"]\'); if (b) b.click();')
    time.sleep(0.6)
    save_shot(wb, out_dir, "web-study-tea-portrait", captured)


def capture_flutter(fb: Browser, out_dir: Path, captured: list[str], mock_base_url: str) -> None:
    time.sleep(2.4)

    def fclick(label: str, button: bool = True) -> None:
        flutter_click(fb, label, button=button)
        time.sleep(0.55)

    # 1. Discover with split preview pane
    fclick(ZH_DISCOVER)
    fclick(ZH_TEA_TITLE, button=False)
    time.sleep(0.35)
    save_shot(fb, out_dir, "flutter-discover-wide", captured)

    # 2. Enter tea study from Discover preview -> Overview -> Begin -> Study (lenient mid + sentence 2)
    fclick(ZH_BEGIN)
    time.sleep(0.55)
    has_begin = fb.run(
        """
        const label = arguments[0];
        return [...document.querySelectorAll('flt-semantics')].some(
            n => (n.getAttribute('aria-label') || n.textContent || '').trim() === label
        );
        """,
        ZH_BEGIN,
    )
    if has_begin:
        scroll_overview_to_end(fb, False)
        tab_to(fb, False, '[data-action="start"]', ZH_BEGIN, max_steps=48)
        fb.keys("\ue007")
        time.sleep(0.75)

    fb.keys("iraltusy")
    time.sleep(0.4)
    save_shot(fb, out_dir, "flutter-study-tea-lenient-wide", captured)

    # 3. Focus Mode wide
    fclick(ZH_FOCUS)
    time.sleep(0.3)
    save_shot(fb, out_dir, "flutter-focus-tea-wide", captured)
    fb.keys("\uE00C")
    time.sleep(0.45)

    # 4. My Practice wide (now with in-progress tea dialogue!)
    fclick(ZH_PRACTICE)
    save_shot(fb, out_dir, "flutter-practice-wide", captured)

    # 5. Portion Preview wide
    fclick(ZH_DISCOVER)
    fclick(ZH_CAT_OFFICE, button=False)
    time.sleep(0.35)
    fclick(ZH_SELECT_PORTION)
    time.sleep(0.45)
    save_shot(fb, out_dir, "flutter-portion-cat-wide", captured)

    # 6. Import Editor wide
    fclick(ZH_DISCOVER)
    fclick(ZH_IMPORT)
    save_shot(fb, out_dir, "flutter-import-wide", captured)

    # 7. Personal wide
    fclick(ZH_FAVORITES)
    save_shot(fb, out_dir, "flutter-personal-wide", captured)

    # 8. Resources + Storage wide
    fclick(ZH_RESOURCES)
    time.sleep(0.3)
    save_shot(fb, out_dir, "flutter-resources-wide", captured)
    fb.size(1320, 1600)
    time.sleep(0.35)
    fclick(ZH_STORAGE_DETAIL)
    fb.size(1320, 900)
    time.sleep(0.35)
    save_shot(fb, out_dir, "flutter-storage-wide", captured)

    # 9. Settings Light wide, Portrait, Remote LLM screens, and Dark wide
    fclick(ZH_SETTINGS)
    save_shot(fb, out_dir, "flutter-settings-wide", captured)
    fb.size(390, 844)
    time.sleep(0.55)
    save_shot(fb, out_dir, "flutter-settings-portrait", captured)
    fb.size(1320, 900)
    time.sleep(0.45)

    seed_sample_llm_config(fb, mock_base_url)
    fclick(ZH_ANALYSIS_SETTINGS, button=False)
    time.sleep(0.55)
    save_shot(fb, out_dir, "flutter-analysis-settings-wide", captured)
    fclick(ZH_API_PROFILES, button=False)
    time.sleep(0.55)
    save_shot(fb, out_dir, "flutter-api-profiles-wide", captured)
    fclick(ZH_OPENAI_NAME, button=False)
    time.sleep(0.55)
    fclick(ZH_TEST_CONN)
    wait_for(
        lambda: ZH_TEST_OK
        in "\n".join(
            fb.run(
                "return [...document.querySelectorAll('flt-semantics')].map(n => (n.getAttribute('aria-label') || n.textContent || '').trim()).filter(Boolean);"
            )
        ),
        "flutter llm test ok",
    )
    time.sleep(0.25)
    save_shot(fb, out_dir, "flutter-api-profile-editor-wide", captured)
    fclick(ZH_BACK)
    time.sleep(0.45)
    fclick(ZH_ROUTING_LINK)
    time.sleep(0.55)
    save_shot(fb, out_dir, "flutter-model-routing-wide", captured)
    fb.size(390, 844)
    time.sleep(0.55)
    save_shot(fb, out_dir, "flutter-model-routing-portrait", captured)
    fb.size(1320, 900)
    time.sleep(0.45)

    fclick(ZH_SETTINGS)
    time.sleep(0.45)
    fclick(ZH_SYSTEM_THEME, button=False)
    time.sleep(0.3)
    fclick(ZH_DARK_THEME, button=False)
    time.sleep(0.5)
    save_shot(fb, out_dir, "flutter-settings-dark-wide", captured)


def main() -> None:
    parser = argparse.ArgumentParser(description="Capture canonical documentation UI screenshots.")
    parser.add_argument(
        "--candidate-dir",
        type=Path,
        default=APP / "artifacts/candidates/0.1.5-rc.14/linux",
        help="Directory containing packaged browser tarballs.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT,
        help="Output directory for canonical PNG screenshots (overwrites existing files).",
    )
    parser.add_argument(
        "--web-tar",
        type=Path,
        default=None,
        help="Explicit Web browser tarball path (overrides --candidate-dir).",
    )
    parser.add_argument(
        "--flutter-tar",
        type=Path,
        default=None,
        help="Explicit Flutter browser tarball path (overrides --candidate-dir).",
    )
    parser.add_argument(
        "--pack-from-tar",
        type=Path,
        default=None,
        help="Optional browser tarball whose ./pack directory overlays the launched build.",
    )
    parser.add_argument(
        "--pack-dir",
        type=Path,
        default=None,
        help="Optional unpacked pack directory or parent directory of per-language packs.",
    )
    parser.add_argument(
        "--frontend",
        choices=("all", "web", "flutter"),
        default="all",
        help="Frontend subset to capture.",
    )
    args = parser.parse_args()

    web_tar = args.web_tar or (args.candidate_dir / "Typologue-browser-web-x86_64-unknown-linux-gnu.tar")
    flutter_tar = args.flutter_tar or (args.candidate_dir / "Typologue-browser-flutter-x86_64-unknown-linux-gnu.tar")
    if args.frontend in ("all", "web"):
        assert web_tar.is_file(), f"missing {web_tar}"
    if args.frontend in ("all", "flutter"):
        assert flutter_tar.is_file(), f"missing {flutter_tar}"

    args.out.mkdir(parents=True, exist_ok=True)
    captured: list[str] = []

    with tempfile.TemporaryDirectory(prefix="typologue-doc-shots.") as td:
        wd = Path(td)
        with ExitStack() as server_stack:
            mock_base_url = start_mock_llm_server(server_stack)
            if args.frontend in ("all", "web"):
                with ExitStack() as stack:
                    wb = launch_archive(stack, web_tar, "web", wd, pack_from_tar=args.pack_from_tar, pack_dir=args.pack_dir)
                    capture_web(wb, args.out, captured, mock_base_url)
            if args.frontend in ("all", "flutter"):
                with ExitStack() as stack:
                    fb = launch_archive(stack, flutter_tar, "flutter", wd, pack_from_tar=args.pack_from_tar, pack_dir=args.pack_dir)
                    capture_flutter(fb, args.out, captured, mock_base_url)

    print(json.dumps({"out": str(args.out), "count": len(captured), "files": captured}, indent=2))


if __name__ == "__main__":
    main()
