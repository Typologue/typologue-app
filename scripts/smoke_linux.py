#!/usr/bin/env python3
"""Exercise actual Tauri windows and inspect the common engine via WebDriver."""

import argparse
import base64
import ctypes as c
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import unicodedata
import urllib.error
import urllib.request
import zipfile

APP = Path(__file__).resolve().parents[1]
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"
PASSAGE_SOURCE_TEXT = """
    const sourceText = node => {
        if (!node) return null;
        const readings = node.matches('.sentence-readings') ? node : node.querySelector('.sentence-readings');
        return readings ? [...readings.querySelectorAll('.reading-base, .sentence-reading-plain')]
            .filter(part => getComputedStyle(part).visibility === 'visible')
            .map(part => part.textContent).join('') : node.textContent;
    };
"""


def available_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def focus_x11_window(width, height):
    """Give the resized Tauri window input focus when Xvfb has no window manager."""
    x11 = c.CDLL('libX11.so.6')
    pointer, window_id = c.c_void_p, c.c_ulong
    x11.XOpenDisplay.argtypes = [c.c_char_p]
    x11.XOpenDisplay.restype = pointer
    x11.XDefaultRootWindow.argtypes = [pointer]
    x11.XDefaultRootWindow.restype = window_id
    x11.XQueryTree.argtypes = [pointer, window_id, c.POINTER(window_id), c.POINTER(window_id),
                              c.POINTER(c.POINTER(window_id)), c.POINTER(c.c_uint)]
    x11.XGetGeometry.argtypes = [pointer, window_id, c.POINTER(window_id),
                                c.POINTER(c.c_int), c.POINTER(c.c_int)] + [c.POINTER(c.c_uint)] * 4
    x11.XFetchName.argtypes = [pointer, window_id, c.POINTER(c.c_char_p)]
    x11.XSetInputFocus.argtypes = [pointer, window_id, c.c_int, c.c_ulong]
    x11.XFree.argtypes = [pointer]
    x11.XCloseDisplay.argtypes = [pointer]
    display = x11.XOpenDisplay(None)
    if not display:
        return
    children = c.POINTER(window_id)()
    try:
        root, parent = window_id(), window_id()
        count = c.c_uint()
        x11.XQueryTree(display, x11.XDefaultRootWindow(display), c.byref(root), c.byref(parent),
                       c.byref(children), c.byref(count))
        for window in children[:count.value]:
            left, top = c.c_int(), c.c_int()
            actual_width, actual_height, border, depth = (c.c_uint() for _ in range(4))
            x11.XGetGeometry(display, window, c.byref(root), c.byref(left), c.byref(top),
                             c.byref(actual_width), c.byref(actual_height), c.byref(border), c.byref(depth))
            if abs(actual_width.value - width) > 32 or abs(actual_height.value - height) > 32:
                continue
            name = c.c_char_p()
            if x11.XFetchName(display, window, c.byref(name)):
                title = name.value
                x11.XFree(name)
                if title == b'Typologue':
                    x11.XSetInputFocus(display, window, 2, 0)
                    break
    finally:
        if children:
            x11.XFree(children)
        x11.XCloseDisplay(display)


def wait_for(check, description, timeout=18):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            result = check()
            if result:
                return result
        except (OSError, RuntimeError) as error:
            last_error = error
        time.sleep(.12)
    raise RuntimeError(f"timeout waiting for {description}: {last_error}")


class Browser:
    def __init__(self, port):
        self.url = f"http://127.0.0.1:{port}"
        self.session = None

    def request(self, method, path, value=None):
        data = json.dumps(value).encode() if value is not None else None
        request = urllib.request.Request(
            self.url + path, data=data, method=method,
            headers={"Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.load(response)["value"]
        except urllib.error.HTTPError as failure:
            raise RuntimeError(f"{method} {path}: {failure.read().decode()}") from failure

    def launch(self, binary):
        response = self.request("POST", "/session", {
            "capabilities": {"alwaysMatch": {"tauri:options": {"application": str(binary)}}}
        })
        self.session = response["sessionId"]

    def remote(self, method, path, value=None):
        return self.request(method, f"/session/{self.session}{path}", value)

    def run(self, source, *args):
        return self.remote("POST", "/execute/sync", {"script": source, "args": args})

    def engine(self, operation, payload=None):
        answer = self.remote("POST", "/execute/async", {"script": """
          const [operation, payload, done] = arguments;
          window.__TAURI__.core.invoke('engine', {request: {operation, payload}})
              .then(value => done({value}), error => done({error}));
        """, "args": [operation, payload]})
        if "error" in answer:
            raise RuntimeError(answer["error"])
        return answer["value"]

    def asset(self, name):
        return self.remote("POST", "/execute/async", {"script": """
          const [path, done] = arguments;
          fetch(path).then(response => response.json()).then(done, () => done(null));
        """, "args": [name]})

    def screenshot(self, path):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(base64.b64decode(self.remote("GET", "/screenshot")))

    def size(self, width, height):
        self.remote("POST", "/window/rect", {"x": 0, "y": 0, "width": width, "height": height})

    def pointer(self, x, y):
        self.remote("POST", "/actions", {"actions": [{
            "type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
            "actions": [{"type": "pointerMove", "duration": 0, "x": x, "y": y},
                        {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}],
        }]})

    def drag(self, start, stop, hold=100):
        self.remote("POST", "/actions", {"actions": [{
            "type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
            "actions": [
                {"type": "pointerMove", "duration": 0, "x": start[0], "y": start[1]},
                {"type": "pointerDown", "button": 0},
                {"type": "pointerMove", "duration": 180, "x": stop[0], "y": stop[1]},
                {"type": "pause", "duration": hold},
                {"type": "pointerUp", "button": 0},
            ],
        }]})
        time.sleep(.12)

    def keys(self, text):
        self.remote("POST", "/actions", {"actions": [{
            "type": "key", "id": "keyboard",
            "actions": [{"type": event, "value": key} for key in text for event in ("keyDown", "keyUp")],
        }]})

    def chord(self, modifier, key):
        self.remote("POST", "/actions", {"actions": [{
            "type": "key", "id": "keyboard",
            "actions": [{"type": event, "value": value} for event, value in (
                ("keyDown", modifier), ("keyDown", key), ("keyUp", key), ("keyUp", modifier),
            )],
        }]})

    def element(self, selector):
        return self.remote("POST", "/element", {"using": "css selector", "value": selector})[ELEMENT]

    def click(self, selector):
        for attempt in range(3):
            try:
                self.remote("POST", f"/element/{self.element(selector)}/click", {})
                return
            except RuntimeError as error:
                if "stale element reference" not in str(error) or attempt == 2:
                    raise
                time.sleep(.1)

    def close(self):
        if self.session:
            self.remote("DELETE", "")
            self.session = None


CATALOG = json.loads((APP / "shared/i18n/zh-CN.json").read_text(encoding="utf-8"))
CHINESE = {label: CATALOG[key] for label, key in {
    "focus": "practice.focus.title", "lookup": "practice.lookup_word",
    "exit": "practice.focus.exit", "back": "draft.back_to_library",
    "settings": "nav.settings", "resources": "nav.resources", "practice": "nav.practice",
    "discover": "nav.discover", "locale": "draft.locale", "chinese": "language.name.zh",
    "english": "language.name.en", "japanese": "language.name.ja", "complete": "draft.complete",
    "learning": "language.learning_language", "overview": "article.overview",
    "start": "practice.begin", "references": "settings.reference_languages",
    "save": "common.save", "order": "settings.reference.global_order",
    "overview_link": "practice.summary.view_article",
}.items()}
CHINESE["cat"] = "\u543e\u8f29\u306f\u732b\u3067\u3042\u308b"
CHINESE["greetings"] = "\u304a\u306f\u3088\u3046\u3054\u3056\u3044\u307e\u3059"


def portion_range_label(start, end):
    if start + 1 == end:
        return CATALOG["portion.sentence_number"].format(number=end)
    return CATALOG["portion.sentence_range"].format(start=start + 1, end=end)


def current_work(library, work_id):
    return next(work for work in library["works"] if work["id"] == work_id and not work.get("historical"))


def label_point(browser, label, button=False):
    return browser.run("""
        const [label, button] = arguments;
        const elements = [...document.querySelectorAll('flt-semantics, flt-semantics *')];
        const candidates = elements.map(e => ({
          text: (e.getAttribute('aria-label') || e.textContent || '').trim(),
          rect: e.getBoundingClientRect(), role: e.getAttribute('role')
        })).filter(x => (!button || x.role === 'button') && x.text.includes(label) && x.rect.width > 0 && x.rect.height > 0 &&
            x.rect.left >= 0 && x.rect.top >= 0 && x.rect.right <= innerWidth && x.rect.bottom <= innerHeight)
            .sort((a, b) => Math.abs(a.text.length - label.length) - Math.abs(b.text.length - label.length) ||
                  Number(!!b.role) - Number(!!a.role) || a.rect.width * a.rect.height - b.rect.width * b.rect.height);
        const item = candidates[0];
        return item ? [Math.round(item.rect.x + item.rect.width / 2), Math.round(item.rect.y + item.rect.height / 2)] : null;
    """, label, button)


def flutter_click(browser, label, button=False):
    x, y = wait_for(lambda: label_point(browser, label, button), "Flutter control " + ascii(label))
    browser.pointer(x, y)


def choose_web_language(browser, selector, tag, *, confirm=False):
    browser.click(selector)
    browser.click(f'dialog.choice-picker [data-choice-option="{tag}"]')
    if confirm:
        browser.click('dialog.choice-picker [data-add]')
    wait_for(lambda: browser.run("return !document.querySelector('dialog.choice-picker');"),
             "language chooser closed")


def has_keyboard_focus(browser, web, selector, label, *, exact=False):
    return browser.run("""
        let target = document.activeElement;
        while (target?.shadowRoot?.activeElement) target = target.shadowRoot.activeElement;
        const name = (target?.getAttribute('aria-label') || target?.textContent || '').trim();
        return arguments[0] ? target?.matches(arguments[1])
            : target?.matches('flt-semantics') && !target.querySelector('flt-semantics')
              && (arguments[3] ? name === arguments[2] : name.includes(arguments[2]));
    """, web, selector, label, exact)


def tab_to(browser, web, selector, label, *, reverse=False, exact=False, max_steps=24):
    visited = []
    for _ in range(max_steps):
        if has_keyboard_focus(browser, web, selector, label, exact=exact):
            return
        visited.append(browser.run("""
            let node = document.activeElement;
            while (node?.shadowRoot?.activeElement) node = node.shadowRoot.activeElement;
            return [node.tagName, node.dataset.action || (node.getAttribute('aria-label') || node.textContent).trim().slice(0, 50)];
        """))
        if reverse:
            browser.chord("\ue008", "\ue004")
        else:
            browser.keys("\ue004")
        if not web:
            time.sleep(.12)
    assert has_keyboard_focus(browser, web, selector, label, exact=exact), (label, visited)


def focused_top(browser):
    return browser.run("""
        let active = document.activeElement;
        while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
        return active.getBoundingClientRect().top;
    """)


def scroll_focused_action(browser, web, amount, *, either_direction=False):
    original = focused_top(browser)
    def scroll_by(delta):
        browser.run("""
            const [web, amount] = arguments;
            if (web) return window.scrollBy(0, amount);
            const x = Math.round(innerWidth * .4), y = Math.round(innerHeight * .6);
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: amount, bubbles: true, cancelable: true,
            }));
        """, web, delta)

    scroll_by(amount)
    if either_direction:
        time.sleep(.25)
        if abs(focused_top(browser) - original) <= 8:
            scroll_by(-amount)
    wait_for(lambda: abs(focused_top(browser) - original) > 8, "scroll the focused review action")
    time.sleep(.25)


def check_original_sentence_layout(browser, web, *, with_speaker=False):
    layout = browser.run("""
        const [web, label] = arguments;
        let focused = document.activeElement;
        while (focused?.shadowRoot?.activeElement) focused = focused.shadowRoot.activeElement;
        const source = focused.getBoundingClientRect();
        const compact = innerWidth < 768;
        const bottom = compact ? (document.querySelector('.rail')?.getBoundingClientRect().top ?? innerHeight - 52)
            : innerHeight;
        const speaker = web ? document.querySelector('.review-active-sentence button.speaker')
            : [...document.querySelectorAll('flt-semantics')].find(node =>
                (node.getAttribute('aria-label') || node.textContent || '').trim() === label);
        const card = document.querySelector('.source-detail .review-context')?.getBoundingClientRect();
        return {top: source.top, bottom: source.bottom, visibleBottom: bottom,
            speaker: speaker?.getBoundingClientRect().width ?? 0, compact, viewport: innerWidth,
            cardWidth: card?.width, cardHeight: card?.height};
    """, web, CATALOG['a11y.read_original_sentence'])
    assert 0 <= layout['top'] < layout['bottom'] <= layout['visibleBottom'], layout
    if with_speaker:
        assert abs(layout['speaker'] - 48) <= 1, layout
    if web:
        assert layout['cardHeight'] >= 170, layout
        if layout['compact']:
            assert layout['viewport'] * .8 < layout['cardWidth'] <= layout['viewport'], layout
        else:
            assert abs(layout['cardWidth'] - 690) <= 1, layout


def personal_source_keys(browser, web, selector, opener_label, source_label, capture=None):
    tab_to(browser, web, selector, opener_label)
    top = focused_top(browser)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="personal-source-content"]', source_label),
             'focus on the anchored source content')
    if web:
        assert browser.run('return document.activeElement.textContent.trim();') == source_label
    if capture:
        capture()
    tab_to(browser, web, '[data-personal="back"]', CATALOG['common.back'], reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, selector, opener_label), 'focus on the exact source opener after Back')
    returned = focused_top(browser)
    assert abs(top - returned) <= 2, (top, returned)


def relationship_graph_shown(browser, frontend, root):
    label = CATALOG["language_elements.relationship_graph_for"].format(item=root)
    return browser.run("""
        return [...document.querySelectorAll('[aria-label]')].some(node =>
            node.getAttribute('aria-label').includes(arguments[0]) &&
            (arguments[1] || node.classList.contains('personal-relation-graph')));
    """, label, frontend == "flutter")


def capture_relationship_graph(browser, frontend, snapshots, name, widescreen_only):
    for layout in (["wide"] if widescreen_only else ["wide", "portrait"]):
        if layout == "portrait":
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait relationship graph")
            time.sleep(.3)
        if frontend == "web":
            graph = browser.run("""
                const node = document.querySelector('.personal-relation-graph');
                node?.parentElement.scrollIntoView({block: 'center'});
                const nodes = [...(node?.querySelectorAll('button') ?? [])];
                return {labels: nodes.map(n => n.querySelector('strong').innerText),
                    fits: nodes.every(n => n.getBoundingClientRect().right <= innerWidth)};
            """)
            assert graph["fits"] and len(graph["labels"]) >= 2, graph
        elif layout == "portrait":
            for _ in range(6):
                browser.run("""
                    const x = Math.round(innerWidth * .92), y = Math.round(innerHeight * .75);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 350, bubbles: true, composed: true, cancelable: true,
                    }));
                """)
                time.sleep(.09)
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{name}-{layout}.png")
    if not widescreen_only:
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "wide relationship graph")
        time.sleep(.3)


def assert_practice_position(before, after, writes):
    assert after["sequence"] == before["sequence"] + writes, (before, after)
    assert after["elapsedMs"] >= before["elapsedMs"], (before, after)
    assert before | {"sequence": after["sequence"], "elapsedMs": after["elapsedMs"]} == after, (before, after)


def run_study(browser, frontend, snapshot_dir, library, widescreen_only=False):
    is_web = frontend == "web"

    def snap(view):
        time.sleep(.22)
        browser.screenshot(snapshot_dir / f"{frontend}-{view}.png")

    def navigate(page):
        if is_web:
            browser.click(f'[data-action="nav-{page}"]')
        else:
            flutter_click(browser, CHINESE[page])

    def set_locale(english):
        language = "en" if english else "zh-CN"
        if is_web:
            browser.run("""
              const control = document.querySelector('#locale-select');
              control.value = arguments[0];
              control.dispatchEvent(new Event('change', {bubbles: true}));
            """, language)
        else:
            flutter_click(browser, CHINESE["chinese"] if english else "English")
            flutter_click(browser, "English" if english else CHINESE["chinese"])
        wait_for(lambda: browser.run("return localStorage.getItem('locale');") == language, "interface locale")

    def open_lesson(lesson, label, *, start=True):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);",
                    f'[data-lesson="{lesson}"]'), "lesson button")
            browser.click(f'[data-lesson="{lesson}"]')
        else:
            flutter_click(browser, label, button=True)
        if start:
            wait_overview()
            start_practice()

    def wait_overview():
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector('.overview-grid');"), "overview")
        else:
            wait_for(lambda: label_point(browser, CHINESE["start"]), "Flutter overview")

    def start_practice():
        if is_web:
            browser.click('[data-action="start"]')
            wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');"), "study sheet")
        else:
            flutter_click(browser, CHINESE["start"])
            wait_for(lambda: label_point(browser, CHINESE["focus"]), "Flutter study sheet")

    def navigate_back():
        if is_web:
            browser.click('[data-action="back"], [data-action="review-back"]')
            wait_for(lambda: browser.run("return !!document.querySelector('#learning-select');"), "library after returning")
        else:
            flutter_click(browser, CHINESE["back"])
            wait_for(lambda: label_point(browser, CHINESE["learning"]), "Flutter library after returning")

    def select_value(selector, value, current, choice):
        if is_web:
            if selector in ("#learning-select", "#sentence-reference"):
                choose_web_language(browser, selector, value)
            else:
                browser.run("""
                    const control = document.querySelector(arguments[0]);
                    control.value = arguments[1];
                    control.dispatchEvent(new Event('change', {bubbles: true}));
                """, selector, value)
        else:
            flutter_click(browser, current)
            flutter_click(browser, choice)

    def contains(text):
        if is_web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def checkpoint(selection):
        return browser.engine("open", selection)["checkpoint"]

    def check_review():
        cat = "\u732b"
        source_line = CHINESE["cat"] + "\u3002"

        def activate(selector, label):
            if is_web:
                wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector),
                         "review control " + selector)
                browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
                browser.click(selector)
            else:
                def stable_point():
                    point = label_point(browser, label, button=True)
                    if point:
                        time.sleep(.18)
                        if label_point(browser, label, button=True) == point:
                            return point
                    elif "review-word-detail" in selector and browser.run("return innerWidth < 768;"):
                        browser.run("""
                            const x = Math.round(innerWidth * .65), y = innerHeight - 140;
                            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                                clientX: x, clientY: y, deltaY: 240, bubbles: true, composed: true, cancelable: true,
                            }));
                        """)
                    return None
                browser.pointer(*wait_for(stable_point, "stable Flutter review control " + ascii(label)))

        for name, size in [
            ("wide", (1320, 880)),
            *([] if widescreen_only else [("portrait", (390, 740))]),
        ]:
            browser.size(*size)
            wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0]", name == "portrait"),
                     "review viewport")
            snap(f"review-article-{name}")
            activate('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
            activate('[data-action="review-word-filter"][data-filter="all"]', CATALOG["common.all"])
            word_label = CATALOG["a11y.view_item"].format(item=cat)
            activate(f'[data-action="review-word-detail"][aria-label="{word_label}"]', word_label)
            wait_for(lambda: contains(CATALOG["review.mark_unfamiliar"]), "word details")
            snap(f"review-word-detail-{name}")
            activate('[data-action="review-unfamiliar"]', CATALOG["review.mark_unfamiliar"])
            wait_for(lambda: contains(CATALOG["review.remove_unfamiliar"]), "saved unfamiliar mark")
            activate('[data-action="review-occurrence"]', source_line)
            wait_for(lambda: contains(CATALOG["review.open_article_overview"]), "pinned original sentence")
            snap(f"review-occurrence-{name}")
            activate('[data-action="review-occurrence-back"]', CATALOG["common.back"])
            wait_for(lambda: contains(CATALOG["review.remove_unfamiliar"]), "word details after opening source")
            activate('[data-action="review-word-back"]', CATALOG["common.back"])
            wait_for(lambda: contains(CATALOG["review.title"]), "review after word details")
            activate('[data-action="review-word-filter"][data-filter="unfamiliar"]', CATALOG["review.unfamiliar_words"])
            wait_for(lambda: contains(cat), "unfamiliar vocabulary")
            snap(f"review-vocabulary-{name}")
            activate(f'[data-action="review-word-detail"][aria-label="{word_label}"]', word_label)
            activate('[data-action="review-unfamiliar"]', CATALOG["review.remove_unfamiliar"])
            wait_for(lambda: contains(CATALOG["review.mark_unfamiliar"]), "removed unfamiliar mark")
            activate('[data-action="review-word-back"]', CATALOG["common.back"])
            wait_for(lambda: contains(CATALOG["review.title"]), "return to review")
            activate('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
            wait_for(lambda: contains(CATALOG["review.first_sentence"]) or contains(CATALOG["review.grammar_filter"]),
                     "grammar sentence filter")
            snap(f"review-grammar-{name}")
            activate('[data-action="review-tab"][data-tab="article"]', CATALOG["review.article_tab"])
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768;"), "widescreen after review")
        time.sleep(.3)

    tracks = [
        ("ja-zh-CN", "soseki-cat-opening", CHINESE["cat"], "wagahaihanekodearunamaehamadanai"),
        ("ja-en", "irodori-greetings", CHINESE["greetings"], "ohayougozaimasukonnichiwa"),
        ("en-zh-CN", "voa-welcome", "Welcome!", "I am PeteNice to meet you"),
    ]
    assert {item[0] for item in tracks} <= {item["id"] for item in library["tracks"]}
    if is_web:
        wait_for(lambda: browser.run("return !!document.querySelector('#learning-select');"), "library")
    else:
        wait_for(lambda: label_point(browser, CHINESE["cat"]), "Flutter library")
    navigate("settings")
    if is_web:
        wait_for(lambda: browser.run("return !!document.querySelector('#locale-select');"), "locale selector")
    else:
        wait_for(lambda: label_point(browser, CHINESE["locale"]), "Flutter locale selector")
    snap("settings-wide")
    set_locale(True)
    if is_web:
        wait_for(lambda: browser.run("return document.body.innerText.includes('Interface language');"), "English interface")
    else:
        wait_for(lambda: label_point(browser, "Interface language"), "English Flutter interface")
    set_locale(False)
    if is_web:
        browser.click('[data-action="references"]')
    else:
        flutter_click(browser, CHINESE["references"])
    wait_for(lambda: contains(CHINESE["order"]), "independent reference language settings")
    snap("references-wide")
    if is_web:
        browser.click('[data-action="reference-up"][data-tag="en"]')
        browser.click('[data-action="reference-down"][data-tag="en"]')
        browser.click('[data-action="save-references"]')
    else:
        english = {"language": CHINESE["english"]}
        remove = CATALOG["settings.reference.remove_language"].format(**english)
        original = wait_for(lambda: label_point(browser, remove), "English reference row")
        flutter_click(browser, CATALOG["draft.priority_up"].format(**english))
        wait_for(lambda: (position := label_point(browser, remove)) and position[1] < original[1],
                 "English reference moved up")
        flutter_click(browser, CATALOG["draft.priority_down"].format(**english))
        wait_for(lambda: label_point(browser, remove) == original, "English reference moved back down")
        flutter_click(browser, CHINESE["save"])
    wait_for(lambda: contains(CHINESE["locale"]), "saved reference languages")
    navigate("resources")
    if is_web:
        wait_for(lambda: browser.run("return !!document.querySelector('.source-list');"), "sources")
    else:
        wait_for(lambda: label_point(browser, "Skywind ECDICT"), "Flutter sources")
    snap("resources-wide")
    navigate("discover")
    wait_for(lambda: contains(CHINESE["cat"]), "offline discovery")
    snap("discover-wide")
    navigate("practice")
    if is_web:
        wait_for(lambda: browser.run("return !!document.querySelector('#learning-select');"), "library reopened")
    else:
        wait_for(lambda: label_point(browser, CHINESE["cat"]), "Flutter library reopened")
    snap("library-wide")
    for track, lesson, label, keys in tracks:
        if track == "en-zh-CN":
            select_value("#learning-select", "en", CHINESE["japanese"], CHINESE["english"])
            wait_for(lambda: contains("Welcome!"), "English passage library")
        selected = {"trackId": track, "lessonId": lesson, "revision": 1}
        open_lesson(lesson, label, start=False)
        wait_overview()
        if track == "ja-zh-CN":
            wait_for(lambda: contains("A nameless cat introduces itself."), "English summary")
            wait_for(lambda: contains("\u4e00\u53ea\u8fd8\u6ca1\u6709\u540d\u5b57\u7684\u732b\u4ecb\u7ecd\u4e86\u81ea\u5df1"), "Chinese summary")
            snap("overview-wide")
            if not widescreen_only:
                browser.size(390, 740)
                wait_for(lambda: browser.run("return innerWidth < 768"), "portrait overview")
                snap("overview-portrait")
                browser.size(1320, 880)
                wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen overview")
        start_practice()
        if track == "ja-en":
            select_value("#sentence-reference", "en", CHINESE["chinese"], CHINESE["english"])
            wait_for(lambda: contains("Good morning."), "English sentence translation")
        if track == "ja-zh-CN":
            browser.keys("wagahai")
            wait_for(lambda: checkpoint(selected)["unit"] == 1, "Japanese particle")
            if is_web:
                assert browser.run("return document.querySelector('.unit.active .reading-romaji').textContent.trim()") == "ha (wa)"
                assert browser.run("return document.querySelector('.unit.active .hint').textContent.trim()") == "ha"
            else:
                wait_for(lambda: contains("ha (wa)"), "Flutter particle pronunciation annotation")
            snap("particle-wide")
            browser.keys("han")
            wait_for(lambda: checkpoint(selected)["typed"] == "n", "partial romaji")
            select_value("#sentence-reference", "en", CHINESE["chinese"], CHINESE["english"])
            wait_for(lambda: contains("I am a cat."), "English sentence translation")
            alternate = {**selected, "trackId": "ja-en"}
            assert checkpoint(alternate)["typed"] == "n"
            select_value("#sentence-reference", "zh-CN", CHINESE["english"], CHINESE["chinese"])
            wait_for(lambda: contains("\u6211\u662f\u4e00\u53ea\u732b"), "Chinese sentence translation")
            snap("study-wide")
            if is_web:
                browser.click('[data-action="focus"]')
            else:
                flutter_click(browser, CHINESE["focus"])
            assert checkpoint(selected)["typed"] == "n"
            snap("focus-wide")
            if is_web:
                browser.click('[data-action="peek"]')
                wait_for(lambda: browser.run("return !!document.querySelector('.peek');"), "Focus lookup")
            else:
                flutter_click(browser, CHINESE["lookup"])
                wait_for(lambda: label_point(browser, CHINESE["exit"]), "Focus lookup")
            snap("focus-lookup-wide")
            browser.keys("\ue00c\ue00c")
            assert checkpoint(selected)["typed"] == "n"
            if is_web:
                wait_for(lambda: browser.run("return !document.querySelector('.shell.focus');"), "exit Focus")
            else:
                wait_for(lambda: label_point(browser, CHINESE["focus"]), "Flutter exit Focus")
            if not widescreen_only:
                browser.size(390, 740)
                wait_for(lambda: browser.run("return innerWidth < 768"), "portrait")
                snap("study-portrait")
                if is_web:
                    browser.click('[data-action="focus"]')
                    wait_for(lambda: browser.run("return !!document.querySelector('.shell.focus');"), "portrait Focus")
                else:
                    flutter_click(browser, CHINESE["focus"])
                    wait_for(lambda: label_point(browser, CHINESE["exit"]), "Flutter portrait Focus")
                snap("focus-portrait")
                browser.keys("\ue00c")
                browser.size(1320, 880)
                wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen")
            navigate_back()
            open_lesson(lesson, label, start=False)
            if is_web:
                wait_for(lambda: browser.run("return !!document.querySelector('.passage');"), "reopened study")
            else:
                wait_for(lambda: label_point(browser, CHINESE["focus"]), "Flutter reopened study")
            assert checkpoint(selected)["typed"] == "n"
            keys = keys[len("wagahaihan"):]
        browser.keys(keys)
        try:
            final = wait_for(lambda: (state if (state := checkpoint(selected))["complete"] else None),
                             "completed passage " + track, timeout=19)
        except RuntimeError as error:
            snap(f"{track}-failed")
            raise RuntimeError(f"{error}; last checkpoint {checkpoint(selected)}") from error
        assert final["errors"] == 0, final
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector('.completion');"), "completion view")
        else:
            wait_for(lambda: label_point(browser, CHINESE["complete"]), "Flutter completion view")
        if track == "en-zh-CN":
            snap("completion-wide")
        if track == "ja-zh-CN":
            check_review()
        navigate_back()
    assert browser.run('return location.protocol !== "http:" || location.hostname === "tauri.localhost";')
    print(f"{frontend}: all three tracks completed with actual keyboard input")


def check_services(browser, library):
    assert library["hasExamples"] and library["canAnalyze"], library["packId"]
    cases = [
        ({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}, 0),
        ({"trackId": "ja-en", "lessonId": "soseki-cat-opening", "revision": 1}, 0),
        ({"trackId": "en-zh-CN", "lessonId": "voa-welcome", "revision": 1}, 1),
    ]
    for selection, sentence in cases:
        address = {"selection": selection, "sentence": sentence}
        audio = browser.engine("speak", address)
        assert audio.startswith("data:audio/wav;base64,UklGR")
        explanation = browser.engine("analyze", address)
        assert explanation and "[end of text]" not in explanation, explanation
    examples = browser.engine("examples", {"selection": cases[-1][0], "sentence": 1})
    assert any(x["referenceId"] == 493913 and x["referenceContributor"] for x in examples), examples
    print(f"{library['build']['frontend']}: packaged IPC, expanded corpus, audio and local analysis verified")


def check_live_overview(browser, frontend, snapshot_dir):
    is_web = frontend == "web"
    ready_label = CATALOG["practice.summary.local"]
    initial_label = CATALOG["practice.summary.pack"]

    def shows(text):
        if is_web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    if is_web:
        selector = '[data-lesson="soseki-cat-opening"]'
        wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), "lesson")
        browser.click(selector)
    else:
        flutter_click(browser, CHINESE["cat"], button=True)
    wait_for(lambda: shows(initial_label), "pack summary while local model is starting")
    if is_web:
        browser.click('[data-action="start"]')
    else:
        flutter_click(browser, CHINESE["start"])
    cases = [
        ("ja-zh-CN", "soseki-cat-opening", ["zh-CN", "en"]),
        ("ja-en", "irodori-greetings", ["en", "zh-CN"]),
        ("en-zh-CN", "voa-welcome", ["zh-CN"]),
    ]
    first = {"trackId": cases[0][0], "lessonId": cases[0][1], "revision": 1}
    wait_for(lambda: shows(CHINESE["focus"]), "typing while the summary loads")
    pending = browser.engine("overviewAnalysis", {"selection": first, "references": cases[0][2]})
    assert pending["state"] == "pending" and pending["cursor"]["articleId"] == first["lessonId"], pending
    browser.keys("wa")
    wait_for(lambda: browser.engine("open", first)["checkpoint"]["typed"] == "wa", "live typing")
    wait_for(lambda: browser.engine("waitForOverview", pending["cursor"])["changed"],
             "published overview update", timeout=150)
    for track, lesson, references in cases:
        selection = {"trackId": track, "lessonId": lesson, "revision": 1}
        request = {"selection": selection, "references": references}

        def generated():
            result = browser.engine("overviewAnalysis", request)
            assert result["state"] not in ("unavailable", "failed"), result
            return result if result["state"] == "ready" else None

        result = wait_for(generated, "live model summary for " + lesson, timeout=150)
        assert set(result["summary"]["translations"]) == set(references), result
        assert browser.engine("overviewAnalysis", {**request, "references": references[::-1]}) == result
        if selection == first:
            wait_for(lambda: shows(ready_label) and shows(result["summary"]["translations"]["en"]),
                     "generated summary and reference translation in the study pane")
            browser.screenshot(snapshot_dir / f"{frontend}-generated-summary-wide.png")
        print(f"{frontend} {lesson}: {json.dumps(result['summary'], ensure_ascii=False)}", flush=True)


def summary_translation_retry_fixture(root):
    root.mkdir()
    runner = root / "analysis"
    runner.write_text(
        "#!/usr/bin/env python3\n"
        "import json, sys, time\n"
        "from pathlib import Path\n"
        "root = Path(sys.argv[0]).parent\n"
        "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text(encoding='utf-8')\n"
        "system, _, body = prompt.partition('<|im_start|>user\\n')\n"
        "source = json.loads(body.split('<|im_end|>', 1)[0])\n"
        "fixture = json.loads((root / 'contents.json').read_text(encoding='utf-8'))\n"
        "trace = root / 'requests.jsonl'\n"
        "previous = [json.loads(line) for line in trace.read_text().splitlines()] if trace.exists() else []\n"
        "if isinstance(source, list):\n"
        "    event = 'summary'\n"
        "    assert [row['text'] for row in source] == fixture['sentences']\n"
        "    result = {'text': fixture['summary'], 'evidence': [2, 1]}\n"
        "else:\n"
        "    assert source == fixture['summary']\n"
        "    event = 'en' if 'using English words only' in system else 'zh-CN'\n"
        "    result = {'text': fixture['translations'][event]}\n"
        "    if event == 'en' and previous.count('en') < 2: result['text'] = fixture['summary']\n"
        "with trace.open('a', encoding='utf-8') as log: log.write(json.dumps(event) + '\\n')\n"
        "releases = {1: 'continue-failed-retry', 2: 'continue', 3: 'continue-prepare'}\n"
        "if event == 'en' and (release := releases.get(previous.count('en'))):\n"
        "    deadline = time.monotonic() + 25\n"
        "    while not (root / release).exists() and time.monotonic() < deadline: time.sleep(0.05)\n"
        "print(json.dumps(result, ensure_ascii=False))\n",
        encoding="ascii",
    )
    runner.chmod(0o700)
    model = root / "model-placeholder.gguf"
    model.touch()
    return {"TYPOLOGUE_LLAMA_COMPLETION": str(runner), "TYPOLOGUE_MODEL": str(model)}


def compact_overview_start(browser, web):
    return browser.run("""
        const [web, start, discover] = arguments;
        const buttons = web ? [] : [...document.querySelectorAll('flt-semantics[role=button]')];
        const named = label => buttons.find(node => (node.getAttribute('aria-label') || node.textContent).trim() === label);
        const action = web ? document.querySelector('.overview-start') : named(start);
        const navigation = web ? document.querySelector('.rail') : named(discover);
        const rect = action?.getBoundingClientRect();
        const nav = navigation?.getBoundingClientRect();
        if (!rect || !nav || rect.height < 47 || rect.top <= 0 || rect.bottom > nav.top ||
            nav.top - rect.bottom > 45 || Math.abs(rect.width - (innerWidth - 30)) > 3) return null;
        return [Math.round(rect.top), Math.round(rect.bottom)];
    """, web, CHINESE["start"], CHINESE["discover"])


def scroll_overview_to_end(browser, web):
    browser.run("""
        if (arguments[0]) {
            window.scrollTo(0, document.documentElement.scrollHeight);
        } else {
            const x = innerWidth / 2, y = innerHeight / 2;
            document.elementFromPoint(x, y).dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: 50_000, bubbles: true, composed: true, cancelable: true,
            }));
        }
    """, web)


def compact_overview_text_visible(browser, web, text, action):
    if not web:
        point = label_point(browser, text)
        return point and point[1] < action[0] - 8
    return browser.run("""
        const line = [...document.querySelectorAll('.overview-grid p')]
            .find(node => node.textContent.trim() === arguments[0]);
        const rect = line?.getBoundingClientRect();
        return !!rect && rect.top >= 0 && rect.bottom <= arguments[1];
    """, text, action[0])


def check_summary_translation_retry(browser, frontend, snapshots, widescreen_only, fixture):
    web = frontend == "web"
    title = "I Am a Cat"
    sentences = [CHINESE["cat"] + "\u3002", "\u540d\u524d\u306f\u307e\u3060\u7121\u3044\u3002"]
    summary = "\u540d\u524d\u306e\u306a\u3044\u732b\u304c\u81ea\u5206\u306e\u3053\u3068\u3092\u8a9e\u308b\u3002"
    english = "A nameless cat introduces itself."
    chinese = "\u4e00\u53ea\u65e0\u540d\u7684\u732b\u4ecb\u7ecd\u81ea\u5df1\u3002"
    fixture.joinpath("contents.json").write_text(json.dumps({
        "sentences": sentences, "summary": summary, "translations": {"en": english, "zh-CN": chinese},
    }), encoding="utf-8")
    article = browser.engine("importArticle", {
        "requestId": "summary-language-retry", "language": "ja", "title": title,
        "source": {"kind": "text", "text": "".join(sentences)},
    })
    selection = {**article["selection"], "trackId": "ja-zh-CN"}
    references = ["zh-CN", "en"]
    request = {"selection": selection, "references": references}
    initial = browser.engine("previewArticleOverview", selection)["checkpoint"]
    lesson = f'[data-lesson="{selection["lessonId"]}"]'
    translation_row = '[data-summary-reference="en"]'
    translation_action = '[data-action="retry-overview-translation"]' + translation_row
    source_control = '.summary-sources summary'
    source_label = CATALOG['practice.summary.sources']

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector(arguments[0]);
                return control?.getClientRects().length && !control.disabled;
            """, selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'nearest'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def shown(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def row_has_keyboard_focus(label):
        return browser.run("""
            const [web, selector, label] = arguments;
            let node = document.activeElement;
            while (node?.shadowRoot?.activeElement) node = node.shadowRoot.activeElement;
            if (web) {
                return node?.matches(selector) && node.textContent.trim() === label &&
                    node.hasAttribute('data-study-keyboard-focus') &&
                    getComputedStyle(node).outlineStyle !== 'none';
            }
            if (!node?.matches('flt-semantics')) return false;
            const names = [node, ...node.querySelectorAll('flt-semantics')]
                .map(item => (item.getAttribute('aria-label') || item.textContent).trim())
                .filter(Boolean);
            return names.length > 0 && names.every(name => name === label);
        """, web, translation_row, label)

    def keyboard_activate_translation(label):
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            width, height = browser.run("return [innerWidth, innerHeight];")
            focus_x11_window(width, height)
            wait_for(lambda: browser.run("return document.hasFocus();"), "window focus before translation action")
        tab_to(browser, web, translation_action, label, exact=True)
        browser.keys("\ue007")

    def trace():
        path = fixture / "requests.jsonl"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def size_overview(width, height):
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "overview width")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
            wait_for(lambda: browser.run("return document.hasFocus();"), "window focus after resizing the overview")

    def cited_sentences_visible(*, above_start=False):
        if web:
            return browser.run("""
                const details = document.querySelector('details.summary-sources');
                if (!details?.open) return false;
                const lines = [...details.querySelectorAll('[data-summary-source]')];
                if (lines.map(line => Number(line.dataset.summarySource)).join(',') !== '1,0') return false;
                const end = arguments[0] ? document.querySelector('.overview-start').getBoundingClientRect().top : innerHeight;
                return lines.every(line => {
                    const rect = line.getBoundingClientRect();
                    return rect.top >= 0 && rect.bottom <= end;
                });
            """, above_start)
        return browser.run("""
            const [label, first, second, start] = arguments;
            const named = [...document.querySelectorAll('flt-semantics')].map(node => ({
                name: (node.getAttribute('aria-label') || node.textContent).trim(),
                rect: node.getBoundingClientRect(),
            })).filter(({rect}) => rect.height && rect.bottom > 0 && rect.top < innerHeight);
            const heading = named.find(({name}) => name === label || name.startsWith(label + '\\n'));
            const end = start ? named.find(({name}) => name === start)?.rect.top : innerHeight;
            const below = name => named.filter(node => node.name === name && heading &&
                node.rect.top >= 0 && node.rect.top >= heading.rect.top && node.rect.bottom <= end &&
                node.rect.left >= heading.rect.left - 2);
            return below(first).some(a => below(second).some(b => b.rect.top > a.rect.top));
        """, source_label, sentences[1], sentences[0], CHINESE['start'] if above_start else None)

    def capture(view):
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-summary-translation-{view}-wide.png")
        if not widescreen_only:
            size_overview(390, 740)
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-summary-translation-{view}-portrait.png")
            size_overview(1320, 880)

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click(lesson, title)
    language = CATALOG["language.name.en"]
    retry = CATALOG["practice.summary.translation_retry"].format(language=language)
    preparing = CATALOG["practice.summary.translation_preparing"].format(language=language)
    prepare = CATALOG["practice.summary.translation_prepare"].format(language=language)
    wait_for(lambda: shown(retry) and shown(summary) and shown(chinese), "cached summary and one failed translation")
    failed = browser.engine("overviewAnalysis", request)
    assert failed["translationStates"] == {"zh-CN": "ready", "en": "failed"}, failed
    assert trace()[0] == "summary" and sorted(trace()[1:]) == ["en", "zh-CN"]
    capture("failed")
    keyboard_activate_translation(retry)
    wait_for(lambda: row_has_keyboard_focus(preparing) and len(trace()) == 4,
             "keyboard focus while retrying the English translation")
    fixture.joinpath("continue-failed-retry").touch()
    wait_for(lambda: shown(retry) and shown(chinese) and
             has_keyboard_focus(browser, web, translation_action, retry, exact=True),
             "keyboard focus returns to the English retry action after failure")

    keyboard_activate_translation(retry)
    wait_for(lambda: shown(preparing) and shown(chinese) and len(trace()) == 5, "one English retry in progress")
    wait_for(lambda: row_has_keyboard_focus(preparing), "keyboard focus on the pending English row in widescreen")
    browser.screenshot(snapshots / f"{frontend}-summary-translation-pending-wide.png")
    assert trace()[-1] == "en"
    if not widescreen_only:
        size_overview(390, 540)
        action = wait_for(lambda: compact_overview_start(browser, web), "full-width Start above navigation during translation")
        scroll_overview_to_end(browser, web)
        wait_for(lambda: compact_overview_text_visible(browser, web, preparing, action), "pending English row scrolls above Start")
        assert row_has_keyboard_focus(preparing), "the pending row lost focus on resize"
        assert compact_overview_start(browser, web) == action
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-summary-translation-pending-portrait.png")
    fixture.joinpath("continue").touch()
    if not widescreen_only:
        wait_for(lambda: browser.engine("overviewAnalysis", request).get("translationStates", {}).get("en") == "ready",
                 "pending English translation completes in portrait")
        scroll_overview_to_end(browser, web)
        wait_for(lambda: compact_overview_text_visible(browser, web, english, action), "ready English translation scrolls above Start")
        wait_for(lambda: row_has_keyboard_focus(english), "keyboard focus on the ready English row in portrait")
        assert compact_overview_start(browser, web) == action
        size_overview(1320, 880)
    wait_for(lambda: shown(english) and shown(chinese), "both summary translations visible")
    wait_for(lambda: row_has_keyboard_focus(english), "keyboard focus on the ready English row in widescreen")
    recovered = browser.engine("overviewAnalysis", request)
    assert recovered["summary"]["digest"] == failed["summary"]["digest"]
    assert recovered["summary"]["translations"] == {"en": english, "zh-CN": chinese}
    assert recovered["summary"]["evidence"] == [1, 0]
    capture("ready")
    tab_to(browser, web, source_control, source_label)
    browser.keys("\ue007")
    wait_for(cited_sentences_visible, "cited original sentences in model order")
    time.sleep(.25)
    browser.screenshot(snapshots / f"{frontend}-summary-sources-wide.png")
    if not widescreen_only:
        size_overview(390, 740)
        scroll_overview_to_end(browser, web)
        wait_for(lambda: cited_sentences_visible(above_start=True), "expanded source sentences above Start after resizing")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-summary-sources-portrait.png")
        size_overview(1320, 880)
    tab_to(browser, web, source_control, source_label)
    browser.keys("\ue007")
    wait_for(lambda: not cited_sentences_visible(), "collapse cited original sentences")

    scope = {"articleId": article["articleId"], "tier": "slim"}
    estimate = browser.engine("estimateAnalysisCleanup", scope)
    browser.engine("trimArticleAnalysis", {
        **scope, "expectedGeneration": estimate["generation"], "mutationId": "summary-translation-slim",
    })
    favorite = browser.engine('editPersonalItem', {
        'target': {'kind': 'sentence', 'selection': selection, 'sentence': 0},
        'expectedVersion': 0, 'mutationId': 'favorite-summary-source', 'action': 'setFavorite', 'favorite': True,
    })
    assert favorite['favorite']
    click('[data-action="overview-back"]', CATALOG["common.back"])
    click('[data-action="nav-favorites"]', CATALOG['nav.favorites'])
    if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
        focus_x11_window(1320, 880)
        wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in the saved summary view')
    tab_to(browser, web, '[data-personal="filter"][data-filter="sentence"]', CATALOG['practice.sentence_tab'], exact=True)
    browser.keys('\ue007')
    wait_for(lambda: shown(title), "saved sentence in the selected filter")
    tab_to(browser, web, '[data-personal="source"]', title)
    browser.keys('\ue007')
    source_action = CATALOG['review.open_article_overview']
    wait_for(lambda: shown(source_action), 'saved source overview action')
    tab_to(browser, web, '[data-personal="open-overview"]', source_action)
    browser.keys('\ue007')
    wait_for(lambda: shown(prepare) and shown(summary), "cached summary with missing translations after slimming")
    keyboard_activate_translation(prepare)
    wait_for(lambda: row_has_keyboard_focus(preparing) and len(trace()) == 6,
             "keyboard focus on the pending English row in the linked overview")
    tab_to(browser, web, source_control, source_label)
    browser.keys("\ue007")
    wait_for(cited_sentences_visible, "read source sentences during translation preparation")
    back = '[data-action="overview-back"]'
    tab_to(browser, web, back, CATALOG["common.back"], reverse=True, exact=True)
    fixture.joinpath("continue-prepare").touch()
    wait_for(lambda: shown(english), "English translation prepared after slimming")
    assert has_keyboard_focus(browser, web, back, CATALOG["common.back"], exact=True), "late result moved keyboard focus"
    assert cited_sentences_visible(), "late translation collapsed the cited originals"
    assert browser.engine("overviewAnalysis", request)["summary"]["translations"] == {"en": english}
    assert trace()[0] == "summary" and sorted(trace()[1:]) == ["en", "en", "en", "en", "zh-CN"]
    assert browser.engine("previewArticleOverview", selection)["checkpoint"] == initial
    print(f"{frontend} summary translations: exact-language retry, scoped preparation and keyboard focus through updates", flush=True)


def check_long_works(browser, frontend, snapshot_dir, library, database, widescreen_only, model_trace):
    is_web = frontend == "web"

    def has_selector(selector):
        return browser.run("return !!document.querySelector(arguments[0]);", selector)

    def flutter_control(label, button=True):
        previous = None

        def settled():
            nonlocal previous
            point = label_point(browser, label, button)
            result = point if point == previous else None
            previous = point
            return result

        browser.pointer(*wait_for(settled, "Flutter control " + ascii(label)))

    def activate(selector, label):
        if is_web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector(arguments[0]);
                return !!control && !control.disabled && control.getClientRects().length > 0;
            """, selector), selector)
            browser.click(selector)
        else:
            flutter_control(label)

    def open_discover_work(work, open_button, *, resume=False):
        preview_label = CATALOG["discover.preview_article"].format(title=work["title"])
        if is_web:
            activate(f'[data-action="discover-preview"][data-preview-kind="work"][data-preview-id="{work["id"]}"]',
                     preview_label)
        else:
            flutter_discover_result(browser, work["title"], work["sentenceCount"])
        action = "practice.continue_practice" if resume else "portion.choose"
        activate(f'#discover-preview-pane {open_button}', CATALOG[action])

    def model_inputs():
        if model_trace is None or not model_trace.exists():
            return []
        return [json.loads(line) for line in model_trace.read_text(encoding="utf-8").splitlines()]

    def source_lines(prompt):
        return isinstance(prompt, list) and prompt and isinstance(prompt[0], dict) and "line" in prompt[0]

    def snap(work, view, width="wide"):
        time.sleep(.22)
        browser.screenshot(snapshot_dir / f"{frontend}-{work}-{view}-{width}.png")

    def wait_preview(start=None, end=None):
        if is_web:
            selector = '.portion-preview[aria-busy="false"]'
            if start is not None:
                selector += f'[data-start="{start}"][data-end="{end}"]'
            wait_for(lambda: has_selector(selector), "portion preview")
        else:
            label = CATALOG["portion.apply_target"] if start is None else portion_range_label(start, end)
            wait_for(lambda: label_point(browser, label), "Flutter portion preview")

    def analysis_count(lesson=None):
        db = sqlite3.connect(database)
        try:
            if lesson is None:
                return db.execute("SELECT COUNT(*) FROM article_analysis").fetchone()[0]
            return db.execute("SELECT COUNT(*) FROM article_analysis WHERE lesson = ?", (lesson,)).fetchone()[0]
        finally:
            db.close()

    def acceptance_order(selection):
        with sqlite3.connect(database) as db:
            return db.execute("SELECT opened FROM work_portions WHERE portion = ? AND revision = ?",
                              (selection["lessonId"], selection["revision"])).fetchone()[0]

    def wait_study():
        wait_for(lambda: has_selector(".study-grid") if is_web else label_point(browser, CHINESE["focus"]),
                 "direct return to the saved Study view")

    def study_fits():
        return browser.run("""
            const passage = document.querySelector('.work-passage');
            if (!passage || !passage.querySelector('.unit.active')) return false;
            const bounds = passage.getBoundingClientRect();
            return bounds.right <= innerWidth + 1 &&
              [...passage.querySelectorAll('.unit, ruby, .hint')].every(element => {
                if (getComputedStyle(element).visibility === 'hidden') return true;
                const rect = element.getBoundingClientRect();
                return rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1;
              });
        """)

    works = {work["id"]: work for work in library["works"] if not work.get("historical")}
    assert set(works) == {"soseki-i-am-a-cat", "miyazawa-the-cat-office"}, works
    assert all("sentences" not in work for work in works.values()), "work bodies leaked into library"
    for index, (work_id, work) in enumerate(works.items()):
        activate('[data-action="nav-discover"]', CHINESE["discover"])
        open_button = f'[data-action="work"][data-work="{work_id}"]'
        preview_start = len(model_inputs())
        open_discover_work(work, open_button)
        wait_preview()
        snap(work_id, "preview")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait preview size")
            wait_preview()
            snap(work_id, "preview", "portrait")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen preview size")
        if is_web:
            browser.run("""
              const control = document.querySelector('#portion-target');
              control.value = '1';
              control.dispatchEvent(new Event('change', {bubbles: true}));
            """)
        else:
            def target_focused():
                flutter_control(CATALOG["portion.target_characters"], button=False)
                return browser.run("return document.activeElement instanceof HTMLInputElement;")

            wait_for(target_focused, "focused Flutter portion target")
            browser.chord("\ue009", "a")
            browser.keys("1")
            wait_for(lambda: browser.run("return document.activeElement?.value === '1';"),
                     "edited Flutter portion target")
            flutter_control(CATALOG["portion.apply_target"])
        wait_preview(0, 1)
        activate('[data-action="portion-adjust"][data-edge="end"][data-step="1"]',
                 CATALOG["portion.end_later"])
        wait_preview(0, 2)
        activate('[data-action="portion-adjust"][data-edge="end"][data-step="-1"]',
                 CATALOG["portion.end_earlier"])
        wait_preview(0, 1)
        if index == 0:
            assert analysis_count() == 0, "unaccepted preview persisted analysis"
        prompts = model_inputs()
        assert not any(source_lines(prompt) for prompt in prompts[preview_start:]), prompts[preview_start:]
        for shortlist in prompts[preview_start:]:
            if isinstance(shortlist, dict) and "candidates" in shortlist:
                assert 2 <= len(shortlist["candidates"]) <= 6, shortlist

        accepted_start = len(prompts)
        activate('[data-action="portion-begin"]', CATALOG["portion.begin_study"])
        if is_web:
            wait_for(lambda: has_selector(".study-grid"), "portion study")
            wait_for(study_fits, "long source text wraps within its study card")
            if not widescreen_only:
                browser.size(390, 740)
                wait_for(lambda: browser.run("return innerWidth < 768") and study_fits(),
                         "long source text wraps within its portrait study card")
                browser.size(1320, 880)
                wait_for(lambda: browser.run("return innerWidth >= 768") and study_fits(), "widescreen study layout")
        else:
            wait_for(lambda: label_point(browser, CHINESE["focus"]), "Flutter portion study")
        address = {"trackId": "ja-zh-CN", "workId": work_id, "revision": work["revision"]}
        plan = browser.engine("workPreview", address)
        assert plan["resume"] and plan["range"] == {"start": 0, "end": 1}, plan
        selected = {"trackId": address["trackId"], "lessonId": plan["resumablePortion"]["lessonId"],
                    "revision": address["revision"]}
        order = acceptance_order(selected)
        opened = browser.engine("previewArticleOverview", selected)
        assert opened["lesson"]["workId"] == work_id
        assert len(opened["lesson"]["sentences"]) == 1
        sentence = opened["lesson"]["sentences"][0]
        keys = "".join(unit["keys"][0] for unit in sentence["units"] if unit["keys"])
        assert len(keys) > 1
        browser.keys(keys[0])
        partial = wait_for(
            lambda: state if (state := browser.engine("previewArticleOverview", selected)["checkpoint"])["accepted"] == 1 else None,
            "partial physical typing checkpoint",
        )
        assert not partial["complete"]
        assert browser.engine("previewArticleOverview", {**selected, "trackId": "ja-en"})["checkpoint"] == partial
        if model_trace:
            def captured_portion():
                return next((lines for lines in model_inputs()[accepted_start:]
                    if source_lines(lines) and lines[0].get("text") == sentence["text"]), None)

            model_lines = wait_for(captured_portion, "accepted portion passed to local runner")
            assert len(model_lines) == 1 and model_lines[0]["line"] == 1, model_lines
        else:
            wait_for(lambda: analysis_count(selected["lessonId"]), "analysis after portion acceptance", timeout=90)
        snap(work_id, "study")

        activate('[data-action="back"]', CHINESE["back"])
        range_label = portion_range_label(0, 1)
        resume_label = CATALOG["portion.resume_range"].format(title=work["title"], range=range_label)
        resume_button = f'[data-action="resume-portion"][data-portion="{selected["lessonId"]}"]'
        def resume_visible():
            return has_selector(resume_button) if is_web else label_point(browser, resume_label)

        wait_for(resume_visible, "the saved range appears in Continue studying")
        snap(work_id, "continue")
        if not widescreen_only:
            browser.size(430, 920)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait Continue studying")
            wait_for(resume_visible, "the saved range stays visible in portrait")
            snap(work_id, "continue", "portrait")
        activate(resume_button, resume_label)
        wait_study()
        resumed = browser.engine("previewArticleOverview", selected)["checkpoint"]
        writes = 2 if library.get("canPausePracticeSessions") else 0
        assert_practice_position(partial, resumed, writes)
        assert acceptance_order(selected) == order

        if not widescreen_only:
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "wide Discover return")
        activate('[data-action="nav-discover"]', CHINESE["discover"])
        open_discover_work(work, open_button, resume=True)
        wait_study()
        from_discover = browser.engine("previewArticleOverview", selected)["checkpoint"]
        assert_practice_position(resumed, from_discover, writes)
        assert acceptance_order(selected) == order
        browser.keys(keys[1:])
        checkpoint = wait_for(
            lambda: state if (state := browser.engine("previewArticleOverview", selected)["checkpoint"])["complete"] else None,
            "completed portion",
        )
        assert checkpoint["errors"] == 0 and checkpoint["accepted"] == len(keys), checkpoint
        current_library = browser.engine("library")
        assert not any(item["workId"] == work_id for item in current_library["resumablePortions"])
        assert any(item["lessonId"] == selected["lessonId"] for item in current_library["completedPortions"])
        if is_web:
            wait_for(lambda: has_selector(".portion-completion"), "portion completion summary")
        else:
            wait_for(lambda: label_point(browser, CATALOG["review.portion_complete"]), "Flutter portion completion")
        snap(work_id, "completion")

        activate('[data-action="review-open"]', CATALOG["review.open"])
        wait_for(
            lambda: has_selector(".review-tabs") if is_web else label_point(browser, CATALOG["review.title"]),
            "completed portion review",
        )
        activate('[data-action="review-back"]', CATALOG["common.back"])
        activate('[data-action="portion-next"]', CATALOG["review.choose_next_portion"])
        wait_preview()
        next_portion = browser.engine("workPreview", address)
        assert next_portion["range"]["start"] == 1 and next_portion["coveredSentences"] == 1, next_portion
        if is_web:
            assert has_selector('.portion-preview[data-start="1"]'), next_portion
        else:
            coverage = CATALOG["portion.covered_sentences"].format(count=1, total=work["sentenceCount"])
            wait_for(lambda: label_point(browser, coverage), "Flutter next portion coverage")
        snap(work_id, "next")
        activate('[data-action="portion-back"]', CATALOG["common.back"])
        wait_for(lambda: has_selector(".portion-completion") if is_web else
                 label_point(browser, CATALOG["review.portion_complete"]), "Back restores the completed portion")
        if work_id == "soseki-i-am-a-cat":
            draft = browser.engine("workPreview", {**address, "start": 27, "end": 29})
            assert draft["characters"] == 58 and not draft["resume"], draft
        print(f"{frontend} {work_id}: {work['sentenceCount']} sentences, exact direct resume, completion and next portion", flush=True)


def check_portion_coverage(browser, frontend, snapshot_dir, widescreen_only):
    web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    address = {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]}
    selected = browser.engine("beginWorkPortion", {**address, "start": 0, "end": 1})
    run_id = "portion-coverage-original"
    study = browser.engine("beginPractice", {"selection": selected, "sessionId": run_id, "inputProfile": {}})
    sentence = study["lesson"]["sentences"][0]
    keys = (study.get("inputKeys") or [[unit["keys"] for unit in sentence["units"]]])[0]
    first_unit = study["checkpoint"]["unit"]
    first_word = keys[first_unit][0]
    partial = browser.engine("input", {"selection": selected, "sequence": study["checkpoint"]["sequence"],
                                      "key": first_word[0]})["checkpoint"]
    assert partial["accepted"] == 1 and partial["typed"] == first_word[0], partial
    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    skipped_label = CATALOG["review.sentence_skipped"]

    def resize(size):
        width, height, _ = size
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];",
                                     width, height), "portion coverage viewport")

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("""
                const node = document.querySelector(arguments[0]);
                return node?.getClientRects().length && !node.disabled;
            """, selector), label)
            browser.click(selector)
        else:
            previous = None

            def settled():
                nonlocal previous
                point = label_point(browser, label, button)
                stable = point if point == previous else None
                previous = point
                return stable

            browser.pointer(*wait_for(settled, "Flutter control " + ascii(label)))

    def checkpoint():
        return browser.engine("previewArticleOverview", selected)["checkpoint"]

    def capture(view, ready):
        for size in sizes:
            resize(size)
            wait_for(ready, f"{size[2]} {view}")
            time.sleep(.25)
            browser.screenshot(snapshot_dir / f"{frontend}-portion-coverage-{view}-{size[2]}.png")
        resize(sizes[0])
        wait_for(ready, f"{view} after restoring the widescreen viewport")

    def resize_for_keyboard(size):
        resize(size)
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*size[:2])
            wait_for(lambda: browser.run("return document.hasFocus();"), "focus the resized review window")

    range_label = portion_range_label(0, 1)
    resume_label = CATALOG["portion.resume_range"].format(title=work["title"], range=range_label)
    resume_button = f'[data-action="resume-portion"][data-portion="{selected["lessonId"]}"]'
    for index, size in enumerate(sizes):
        resize(size)
        click('[data-action="nav-practice"]', CHINESE["practice"])
        click(resume_button, resume_label)
        wait_for(lambda: browser.run("return !!document.querySelector('.work-passage');") if web
                 else label_point(browser, CHINESE["focus"]), "direct resume enters Study")
        resumed = checkpoint()
        assert resumed["sessionId"] == run_id and resumed["typed"] == partial["typed"], resumed
        if index < len(sizes) - 1:
            click('[data-action="back"]', CHINESE["back"])

    browser.keys(first_word[1:])
    before_skip = wait_for(lambda: state if (state := checkpoint())["unit"] > first_unit else None,
                           "keyboard finishes the first source unit")
    skipped_unit = before_skip["unit"]
    skipped_text = sentence["units"][skipped_unit]["text"]
    browser.chord("\ue00a", "n")
    skipped = wait_for(lambda: state if (state := checkpoint()).get("skipped") == [[0, skipped_unit]] else None,
                       "keyboard skips the exact next unit")
    assert skipped["accepted"] == before_skip["accepted"]
    browser.keys("".join(unit[0] for unit in keys[skipped["unit"]:] if unit))
    completed = wait_for(lambda: state if (state := checkpoint())["complete"] else None, "completed mixed portion")
    assert completed["accepted"] > before_skip["accepted"] and completed["errors"] == 0, completed
    assert completed["skipped"] == [[0, skipped_unit]] and completed["sessionId"] == run_id, completed

    def review_ready(selector, heading):
        if not web:
            return (label_point(browser, CATALOG[heading]) and label_point(browser, skipped_label)
                    and label_point(browser, sentence["text"]))
        return browser.run(PASSAGE_SOURCE_TEXT + """
            const [selector, original, skipped, label] = arguments;
            const passage = document.querySelector(selector);
            if (!passage) return false;
            const marks = [...passage.querySelectorAll('mark.review-skipped-unit')]
                .filter(mark => getComputedStyle(mark).visibility === 'visible');
            const labels = [...passage.querySelectorAll('.sentence-coverage')];
            return marks.length === 1 && marks[0].textContent === skipped
                && sourceText(marks[0].closest('.sentence-readings') ?? marks[0].parentElement) === original
                && labels.length === 1 && labels[0].textContent === label;
        """, selector, sentence["text"], skipped_text, skipped_label)

    capture("completion", lambda: review_ready(".portion-excerpt", "review.portion_complete"))
    review_open = '[data-action="review-open"]'
    review_back = '[data-action="review-back"]'
    review_label = CATALOG["review.open"]
    back_label = CATALOG["common.back"]
    click(review_open, review_label)
    capture("review", lambda: review_ready(".review-reading", "review.title"))
    click(review_back, back_label)
    for size in sizes:
        resize_for_keyboard(size)
        tab_to(browser, web, review_open, review_label)
        offset = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, review_back, back_label), "focus Back from completion review")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, review_open, review_label)
                 and abs(focused_top(browser) - offset) <= 2, "restore completion review action and scroll")
        elements = '[data-action="personal-elements"]'
        elements_label = CATALOG["review.language_elements"]
        elements_back = '[data-personal="back"]'
        tab_to(browser, web, elements, elements_label)
        offset = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, elements_back, back_label), "focus Back in portion Language Elements")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, elements, elements_label)
                 and abs(focused_top(browser) - offset) <= 2, "restore portion Language Elements action and scroll")
    resize(sizes[0])
    sessions = browser.engine("listPracticeSessions", {})
    click('[data-action="portion-next"]', CATALOG["review.choose_next_portion"])
    preview = browser.engine("workPreview", address)
    assert preview["range"]["start"] == 1 and preview["coveredSentences"] == 1 and preview["typedSentences"] == 0, preview
    assert preview["sentences"][0]["index"] == 0 and preview["sentences"][0]["coverage"] == "skipped"
    coverage = CATALOG["portion.coverage_detail"].format(typed=0, covered=1, total=work["sentenceCount"])
    next_range = portion_range_label(1, preview["range"]["end"])

    def next_ready(bilingual=False):
        if not web:
            return (label_point(browser, coverage) and label_point(browser, next_range)
                    and label_point(browser, CATALOG["portion.sentence_skipped"])
                    and label_point(browser, sentence["text"])
                    and (not bilingual or label_point(browser, CATALOG["portion.choose_translation_language"], button=True)))
        return browser.run("""
            const [coverage, first, skipped, end, bilingual] = arguments;
            const plan = document.querySelector(`.portion-preview[data-start="1"][data-end="${end}"][aria-busy="false"]`);
            const row = plan?.querySelector('.portion-sentence[data-sentence="0"]');
            return plan?.querySelector('.portion-range-status')?.textContent.includes(coverage)
                && row?.querySelector('p[lang="ja"]')?.textContent === first
                && row.querySelector('.sentence-coverage')?.textContent === skipped
                && (!bilingual || !!row.querySelector('[data-portion-translation="0"]'));
        """, coverage, sentence["text"], CATALOG["portion.sentence_skipped"], preview["range"]["end"], bilingual)

    capture("next", next_ready)
    click('[data-action="portion-bilingual"]', CATALOG["portion.bilingual"], button=False)
    capture("bilingual", lambda: next_ready(bilingual=True))
    assert browser.engine("listPracticeSessions", {}) == sessions
    assert checkpoint() == completed

    click('[data-action="portion-back"]', CATALOG["common.back"])
    wait_for(lambda: review_ready(".portion-excerpt", "review.portion_complete"), "return to completed portion")

    later = browser.engine("beginWorkPortion", {**address, "start": 2, "end": 3})
    covered = browser.engine("open", later)
    typed = covered["checkpoint"]
    later_sentence = covered["lesson"]["sentences"][0]
    later_keys = (covered.get("inputKeys") or [[unit["keys"] for unit in later_sentence["units"]]])[0]
    for unit in later_keys:
        if unit:
            for key in unit[0]:
                reply = browser.engine("input", {"selection": later, "sequence": typed["sequence"], "key": key})
                assert not reply["rejected"]
                typed = reply["checkpoint"]
    assert typed["complete"]
    unfinished = browser.engine("beginWorkPortion", {**address, "start": 4, "end": 5})
    paused = browser.engine("open", unfinished)["checkpoint"]
    assert not paused["complete"]
    ordinary = browser.engine("workPreview", address)
    assert ordinary["resume"] and ordinary["range"] == {"start": 4, "end": 5}
    saved_sessions = browser.engine("listPracticeSessions", {})
    next_button = '[data-action="portion-next"]'
    next_label = CATALOG["review.choose_next_portion"]
    preview_back = '[data-action="portion-back"]'
    back_label = CATALOG["common.back"]

    for size in sizes:
        resize_for_keyboard(size)
        tab_to(browser, web, next_button, next_label)
        offset = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, preview_back, back_label), "Back gets focus in the next unread preview")
        if web:
            wait_for(lambda: browser.run("""
                return !!document.querySelector('.portion-preview[aria-busy="false"][data-start="1"][data-end="2"]');
            """), "next unread preview fills the gap before the covered sentence")
        else:
            wait_for(lambda: label_point(browser, portion_range_label(1, 2)), "next unread preview fills the one-sentence gap")
        time.sleep(.2)
        browser.screenshot(snapshot_dir / f"{frontend}-portion-next-unread-{size[2]}.png")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, next_button, next_label)
                 and abs(focused_top(browser) - offset) <= 2, "return to the same completion action and scroll position")
    assert browser.engine("listPracticeSessions", {}) == saved_sessions
    assert browser.engine("open", unfinished)["checkpoint"] == paused
    assert checkpoint() == completed
    resize(sizes[0])

    click('[data-action="review-library"]', CHINESE["back"])
    review_row = f'[data-action="review-completed-portion"][data-portion="{selected["lessonId"]}"]'
    row_label = CATALOG["portion.review_range"].format(title=work["title"], range=range_label)
    for size in sizes:
        resize_for_keyboard(size)
        tab_to(browser, web, review_row, row_label)
        scroll_focused_action(browser, web, 130)
        offset = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, review_back, CHINESE["back"])
                 and review_ready(".review-reading", "review.title"), "open exact completed portion from My Practice")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, review_row, row_label)
                 and abs(focused_top(browser) - offset) <= 2, "Back returns to the same completed portion list row")
        time.sleep(.2)
        browser.screenshot(snapshot_dir / f"{frontend}-portion-review-return-{size[2]}.png")
    assert browser.engine("listPracticeSessions", {}) == saved_sessions
    assert checkpoint() == completed
    resize_for_keyboard(sizes[0])
    tab_to(browser, web, review_row, row_label)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, web, review_back, CHINESE["back"]), "reopen completed portion review")
    replacement = browser.engine("beginPractice", {
        "selection": selected, "sessionId": "portion-coverage-replacement", "inputProfile": {},
        "replace": {"sessionId": run_id, "expectedVersion": completed["sequence"]},
    })["checkpoint"]
    assert not replacement.get("skipped") and not replacement["complete"], replacement
    browser.keys("\ue007")
    wait_for(lambda: browser.run("return !!document.querySelector('.library-groups');") if web
             else label_point(browser, CATALOG["review.completed_portions"]), "return to My Practice and refresh history")

    tab_to(browser, web, '[data-action="archive-toggle"]', CATALOG["history.archive.show"])
    browser.keys("\ue007")
    archive_row = f'[data-action="archive-open"][data-session="{run_id}"]'
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", archive_row), "load archived run")
    tab_to(browser, web, archive_row, CATALOG["history.archive.action"].format(title=work["title"]), exact=True)
    browser.keys("\ue007")
    capture("archive", lambda: review_ready(".review-reading", "review.title"))
    assert browser.engine("resumePractice", {"sessionId": run_id})["checkpoint"] == completed
    assert checkpoint() == replacement
    print(f"{frontend} portion coverage: exact resumed run and skipped unit, completion and review markers, "
          "typed-versus-covered progress in both display modes, next unread range and keyboard return, "
          "review returns to both origins, and archived review", flush=True)


def check_portion_revisit(browser, frontend, snapshot_dir, database, widescreen_only):
    web = frontend == "web"
    title = "\u543e\u8f29\u306f\u732b\u3067\u3042\u308b\uff08\u5192\u982d\uff09"
    track = "ja-zh-CN"
    source = browser.engine("workPreview", {"trackId": track, "workId": "soseki-i-am-a-cat", "revision": 1})
    originals = [row["text"] for row in source["sentences"][:8]]
    assert len(originals) == 8
    article = browser.engine("importArticle", {
        "requestId": "portion-revisit-fixture", "language": "ja", "title": title,
        "source": {"kind": "text", "text": "\n".join(originals)},
    })
    address = {"trackId": track, "workId": article["articleId"], "revision": article["revision"]}
    scope = {"articleId": article["articleId"]}

    def resume(run_id):
        return browser.engine("resumePractice", {"sessionId": run_id})

    def seed(start, end, run_id, skip_first=False):
        selection = browser.engine("beginWorkPortion", {**address, "start": start, "end": end})
        study = browser.engine("beginPractice", {"selection": selection, "sessionId": run_id, "inputProfile": {}})
        assert [line["text"] for line in study["lesson"]["sentences"]] == originals[start:end]
        result = browser.remote("POST", "/execute/async", {"script": """
            const [selection, study, skipFirst, done] = arguments;
            const invoke = (operation, payload) => window.__TAURI__.core.invoke('engine', {request:{operation,payload}});
            (async () => {
                let checkpoint = study.checkpoint;
                let skipped;
                if (skipFirst) {
                    skipped = checkpoint.unit;
                    ({checkpoint} = await invoke('skipWord', {selection, sequence:checkpoint.sequence}));
                }
                let accepted = 0;
                while (!checkpoint.complete) {
                    const {sentence,unit} = checkpoint;
                    const keys = study.inputKeys?.[sentence]?.[unit] ?? study.lesson.sentences[sentence].units[unit].keys;
                    if (!keys[0]) throw Error('The pinned cursor has no spelling');
                    const version = checkpoint.sequence;
                    for (const key of keys[0]) {
                        const next = await invoke('input', {selection, sequence:checkpoint.sequence, key});
                        if (next.rejected) throw Error('The engine rejected its own spelling');
                        checkpoint = next.checkpoint;
                        accepted++;
                    }
                    if (checkpoint.sequence === version) throw Error('The seed cursor did not advance');
                }
                return {checkpoint, accepted, skipped};
            })().then(done, failure => done({error:failure.detail || String(failure)}));
        """, "args": [selection, study, skip_first]})
        assert not result.get("error"), result
        after = resume(run_id)
        assert after["checkpoint"] == result["checkpoint"] and after["session"]["current"], after
        assert after["checkpoint"]["accepted"] == result["accepted"] and after["checkpoint"]["errors"] == 0
        expected_skips = [[0, result["skipped"]]] if skip_first else []
        assert after["checkpoint"].get("skipped", []) == expected_skips, after["checkpoint"]
        return selection, after

    original_id = "portion-revisit-original"
    first, original = seed(0, 1, original_id, skip_first=True)
    last, tail = seed(1, 8, "portion-revisit-tail")
    assert first["lessonId"] != last["lessonId"]
    finished = browser.engine("workPreview", address)
    assert finished["finished"] and finished["range"] == {"start": 8, "end": 8}, finished
    assert (finished["coveredSentences"], finished["typedSentences"]) == (8, 7), finished
    assert (finished["sentences"][0]["index"], finished["sentences"][0]["text"],
            finished["sentences"][0]["coverage"]) == (0, originals[0], "skipped"), finished

    def stored():
        with sqlite3.connect(database) as db:
            ranges = db.execute(
                "SELECT portion, start, end, opened FROM work_portions WHERE work = ? ORDER BY start, end",
                (article["articleId"],),
            ).fetchall()
        return browser.engine("listPracticeSessions", scope), ranges

    before = stored()
    assert [row[:3] for row in before[1]] == [(first["lessonId"], 0, 1), (last["lessonId"], 1, 8)]

    def click(selector, label, direction=0, button=True):
        if web:
            wait_for(lambda: browser.run("""
                const node = document.querySelector(arguments[0]);
                return node?.getClientRects().length && !node.disabled;
            """, selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block:'nearest'});", selector)
            browser.click(selector)
        else:
            def visible():
                point = label_point(browser, label, button)
                if point and 16 < point[1] < 855:
                    return point
                if direction:
                    browser.run("""
                        const x = Math.round(innerWidth * .92), y = Math.round(innerHeight * .7);
                        document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                            clientX:x, clientY:y, deltaY:arguments[0], bubbles:true, cancelable:true,
                        }));
                    """, direction * 290)

            browser.pointer(*wait_for(visible, f"Flutter control {label}"))

    def complete_view():
        return browser.run("return !!document.querySelector('.portion-completion');") if web else (
            label_point(browser, CATALOG["review.portion_complete"]))

    def ready(selected, bilingual=False):
        if web:
            start, end = (0, 1) if selected else (8, 8)
            return browser.run("""
                const [start,end,original,skipped,label,wanted,coverage,bilingual] = arguments;
                const preview = document.querySelector(
                    `.portion-preview[data-start="${start}"][data-end="${end}"][aria-busy="false"]`);
                const row = preview?.querySelector('.portion-sentence[data-sentence="0"]');
                const begin = preview?.querySelector('[data-action="portion-begin"]');
                const useWindow = preview?.querySelector('[data-action="portion-use-window"]');
                return row?.querySelector('p[lang="ja"]')?.textContent === original
                    && row.querySelector('.sentence-coverage')?.textContent === skipped
                    && preview.querySelector('.portion-range-status strong')?.textContent === label
                    && preview.querySelector('[data-portion-covered]')?.textContent === coverage
                    && row.classList.contains('selected') === wanted && begin?.disabled === !wanted
                    && (!bilingual || !!row.querySelector('[data-portion-translation="0"]'))
                    && (wanted || (useWindow && !useWindow.hidden && !useWindow.disabled));
            """, start, end, originals[0], CATALOG["portion.sentence_skipped"],
                selected_label if selected else CATALOG["portion.work_complete"], selected, coverage_label, bilingual)
        return (label_point(browser, selected_label if selected else CATALOG["portion.work_complete"])
                and label_point(browser, coverage_label)
                and label_point(browser, CATALOG["portion.sentence_skipped"])
                and label_point(browser, originals[0])
                and (not bilingual or label_point(browser, CATALOG["portion.choose_translation_language"], button=True))
                and (selected or label_point(browser, CATALOG["portion.select_window_start"], button=True)))

    def snapshots(view, selected, bilingual=False):
        for width, height, name in sizes:
            browser.size(width, height)
            wait_for(lambda: browser.run("return innerWidth === arguments[0];", width) and ready(selected, bilingual),
                     f"{view} in {name}")
            time.sleep(.2)
            if not web:
                bounds = browser.run("""
                    const first = arguments[0];
                    const rect = node => node.getBoundingClientRect().toJSON();
                    const sheet = [...document.querySelectorAll('flt-semantics[role="group"]')]
                        .filter(node => node.textContent.includes(first))
                        .map(rect).filter(row => row.height >= 130 && row.width > 180)
                        .sort((a,b) => a.height-b.height)[0];
                    const text = [...document.querySelectorAll('flt-semantics, flt-semantics *')]
                        .filter(node => (node.getAttribute('aria-label') || node.textContent || '').trim() === first)
                        .map(rect).filter(row => row.height > 8 && row.width > 30)
                        .sort((a,b) => a.height-b.height)[0];
                    return {sheet,text};
                """, originals[0])
                sheet, text = bounds.get("sheet"), bounds.get("text")
                assert sheet and text and text["top"] >= sheet["top"] - 1 and text["bottom"] <= sheet["bottom"] + 1, bounds
                anchor = (text["top"] - sheet["top"], text["height"])
                if bilingual:
                    previous = mono_anchors[name, selected]
                    assert all(abs(a - b) <= 2 for a, b in zip(anchor, previous)), (anchor, previous)
                else:
                    mono_anchors[name, selected] = anchor
            browser.screenshot(snapshot_dir / f"{frontend}-portion-revisit-{view}-{name}.png")
        browser.size(*sizes[0][:2])
        wait_for(lambda: browser.run("return innerWidth >= 768;") and ready(selected, bilingual),
                 f"{view} returned to wide")

    sizes = [(1320, 880, "wide")]
    mono_anchors = {}
    if not widescreen_only:
        sizes.append((430, 920, "portrait"))
    selected_label = portion_range_label(0, 1)
    coverage_label = CATALOG["portion.coverage_detail"].format(typed=7, covered=8, total=8)
    click('[data-action="nav-practice"]', CHINESE["practice"])
    if web:
        click(f'[data-action="review-completed-portion"][data-portion="{last["lessonId"]}"]', CATALOG["review.open"])
    else:
        caption = portion_range_label(1, 8)

        def history_button():
            range_point = label_point(browser, caption)
            if not range_point:
                return None
            return browser.run("""
                const [rangeY,action] = arguments;
                const entries = [...document.querySelectorAll('flt-semantics, flt-semantics *')].map(node => ({
                    text:(node.getAttribute('aria-label') || node.textContent || '').trim(),
                    role:node.getAttribute('role'), rect:node.getBoundingClientRect(),
                })).filter(row => row.rect.width && row.rect.height && row.rect.top >= 0 && row.rect.bottom <= innerHeight);
                const center = rect => (rect.top + rect.bottom) / 2;
                const actions = entries.filter(row => row.role === 'button' && row.text.includes(action));
                actions.sort((a,b) => Math.abs(center(a.rect)-rangeY) - Math.abs(center(b.rect)-rangeY) ||
                                     a.rect.width * a.rect.height - b.rect.width * b.rect.height);
                const rect = actions[0]?.rect;
                return rect && Math.abs(center(rect)-rangeY) < 45
                    ? [Math.round((rect.right+rect.left)/2),Math.round(center(rect))] : null;
            """, range_point[1], CATALOG["review.open"])
        browser.pointer(*wait_for(history_button, "exact completed Flutter range"))
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector('.review-tabs');"), "last saved portion review")
    else:
        wait_for(lambda: label_point(browser, CATALOG["review.title"]) and label_point(browser, originals[1]),
                 "last saved portion review and original opening")
    click('[data-action="review-back"]', CATALOG["common.back"], direction=-1)
    wait_for(complete_view, "completion view of the last saved range")
    row_selector = '[data-action="portion-select-sentence"][data-index="0"]'
    row_label = CATALOG["portion.select_sentence_number"].format(number=1)
    for cancel in (True, False):
        click('[data-action="portion-next"]', CATALOG["review.choose_next_portion"], direction=1)
        wait_for(lambda: ready(False), "completed work opens with the skipped first sentence")
        if cancel:
            snapshots("preview", selected=False)
        else:
            click('[data-action="portion-bilingual"]', CATALOG["portion.bilingual"], button=False)
            snapshots("bilingual-preview", selected=False, bilingual=True)
        click(row_selector, row_label)
        wait_for(lambda: ready(True, bilingual=not cancel), "first source row selects the exact one-sentence range")
        assert stored() == before
        if cancel:
            snapshots("selected", selected=True)
            click('[data-action="portion-back"]', CATALOG["common.back"], direction=-1)
            wait_for(complete_view, "cancel returns to the same completion view")
            assert stored() == before
            assert resume(original_id)["checkpoint"] == original["checkpoint"]
            assert resume(tail["session"]["id"])["checkpoint"] == tail["checkpoint"]
        else:
            snapshots("bilingual-selected", selected=True, bilingual=True)

    click('[data-action="portion-begin"]', CATALOG["portion.begin_study"], direction=1)
    wait_for(lambda: browser.run("return !!document.querySelector('.work-passage');") if web else
             label_point(browser, CHINESE["focus"]), "fresh Study after accepting the revisited range")
    current = browser.engine("open", first)
    checkpoint = current["checkpoint"]
    assert checkpoint["sessionId"] != original_id and not checkpoint["complete"]
    assert checkpoint["accepted"] == checkpoint["errors"] == 0 and not checkpoint.get("skipped")
    assert [row["text"] for row in current["lesson"]["sentences"]] == originals[:1]
    assert current["session"]["selection"] == first and current["session"]["portionId"] == first["lessonId"]
    assert current["planId"] == original["planId"] and current["session"]["parseId"] == original["session"]["parseId"]
    prior = resume(original_id)
    assert prior["session"]["status"] == "completed" and not prior["session"]["current"]
    assert prior["checkpoint"] == original["checkpoint"]
    keys = (current.get("inputKeys") or [[unit["keys"] for unit in current["lesson"]["sentences"][0]["units"]]])[0]
    typed = "".join(unit[0] for unit in keys if unit)
    browser.keys(typed)
    wait_for(complete_view, "clean physical input completes the revisited sentence")
    clean = resume(checkpoint["sessionId"])["checkpoint"]
    assert clean["complete"] and clean["accepted"] == len(typed) and clean["errors"] == 0 and not clean.get("skipped")
    upgraded = browser.engine("workPreview", {**address, "windowStart": 0})
    assert (upgraded["coveredSentences"], upgraded["typedSentences"]) == (8, 8), upgraded
    assert [row["text"] for row in upgraded["sentences"]] == originals
    assert all(row["coverage"] == "typed" for row in upgraded["sentences"])
    assert resume(original_id)["checkpoint"] == original["checkpoint"]
    assert resume(tail["session"]["id"])["checkpoint"] == tail["checkpoint"]
    print(f"{frontend} portion revisit: skipped first row opens without a draft, cancel preserves saved runs, "
          "and clean physical input upgrades exact [0,1] coverage while archiving the original", flush=True)


def check_portion_handles(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    work_id = "soseki-i-am-a-cat"
    work = current_work(browser.engine("library"), work_id)
    second = browser.engine("workPreview", {"trackId": "ja-zh-CN", "workId": work_id,
                          "revision": work["revision"], "windowStart": 1})["sentences"][0]["text"]

    def activate(selector, label):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            previous = None

            def settled():
                nonlocal previous
                point = label_point(browser, label)
                stable = point if point == previous else None
                previous = point
                return stable

            browser.pointer(*wait_for(settled, "settled Flutter control " + ascii(label)))

    def point(selector, label):
        if not is_web:
            return label_point(browser, label)
        return browser.run("""
            const node = document.querySelector(arguments[0]);
            if (!node) return null;
            const box = node.getBoundingClientRect();
            return [Math.round(box.left + box.width / 2), Math.round(box.top + box.height / 2)];
        """, selector)

    def marker(edge):
        if is_web:
            return wait_for(lambda: point(f'[data-portion-handle="{edge}"]', ''), f"{edge} marker")
        # Flutter's semantic wrapper has the actual hit box. Its native range input can be wider in WebKit.
        return wait_for(lambda: browser.run("""
            const label = arguments[0];
            const handle = [...document.querySelectorAll('flt-semantics[aria-label]')]
                .find(node => node.getAttribute('aria-label').startsWith(label));
            if (!handle) return null;
            const box = handle.getBoundingClientRect();
            if (box.width <= 0 || box.height <= 0) return null;
            return [Math.round(box.left + box.width / 2), Math.round(box.top + box.height / 2)];
        """, CATALOG[f"portion.drag_{edge}"]), f"{edge} marker")

    def has_range(start, end):
        if is_web:
            return browser.run("return !!document.querySelector(arguments[0]);",
                               f'.portion-preview[data-start="{start}"][data-end="{end}"][aria-busy="false"]')
        return label_point(browser, portion_range_label(start, end))

    def wait_range(start, end):
        wait_for(lambda: has_range(start, end), f"portion range {start}:{end}")

    sizes = ((1320, 880, "wide"),) if widescreen_only else ((1320, 880, "wide"), (390, 740, "portrait"))
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", width < 768), "portion viewport")
        time.sleep(.22)
        activate('[data-action="nav-practice"]', CHINESE["practice"])
        activate(f'[data-action="work"][data-work="{work_id}"]', CATALOG["portion.open_work"].format(title=work["title"]))
        if is_web:
            wait_for(lambda: point('#portion-target', ''), "portion target field")
            browser.run("""
                const target = document.querySelector('#portion-target');
                target.value = '1';
                target.dispatchEvent(new Event('change', {bubbles: true}));
            """)
        else:
            flutter_click(browser, CATALOG["portion.target_characters"])
            browser.chord("\ue009", "a")
            browser.keys("1")
            flutter_click(browser, CATALOG["portion.apply_target"])
        wait_range(0, 1)
        second_point = wait_for(lambda: point('[data-sentence="1"]', second), "second source sentence")
        browser.drag(marker("end"), second_point)
        wait_range(0, 2)
        if is_web:
            browser.run("document.querySelector('[data-portion-handle=end]').focus();")
        browser.keys("\ue013")
        wait_range(0, 1)
        second_point = wait_for(lambda: point('[data-sentence="1"]', second), "second source sentence")
        browser.drag(marker("end"), second_point)
        wait_range(0, 2)
        second_point = wait_for(lambda: point('[data-sentence="1"]', second), "selected second source sentence")
        browser.drag(marker("start"), second_point)
        wait_range(1, 2)
        time.sleep(.24)
        browser.screenshot(snapshot_dir / f"{frontend}-portion-handles-{layout}.png")
        handle = marker("end")
        browser.drag(handle, [handle[0], height - 100], hold=700)
        wait_for(lambda: any(has_range(1, end) for end in range(3, 37)), "edge scrolling extends the selection")
        activate('[data-action="portion-restore"]', CATALOG["portion.restore_suggestion"])
        wait_range(0, 1)
    print(f"{frontend} portion handles: inline drag, keyboard, edge scroll and restore", flush=True)


def check_portion_scrolling(browser, frontend, snapshot_dir, widescreen_only):
    web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    address = {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]}
    work_action = f'[data-action="work"][data-work="{work["id"]}"]'
    work_name = CATALOG["portion.open_work"].format(title=work["title"])
    sessions = browser.engine("listPracticeSessions", {})

    def click(selector, label, *, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector), label)
            browser.click(selector)
        else:
            previous = None

            def settled():
                nonlocal previous
                point = label_point(browser, label, button)
                stable = point if point == previous else None
                previous = point
                return stable

            browser.pointer(*wait_for(settled, "settled Flutter control " + ascii(label)))

    browser.run("""
        const core = window.__TAURI__.core;
        const invoke = core.invoke.bind(core);
        const probe = window.typologueScrollProbe = {windows: [], translations: [], starts: [], hold: false};
        const intercept = (command, args) => {
            const {operation, payload} = args?.request ?? {};
            const response = invoke(command, args);
            if (operation === 'discoverPreview' && payload.kind === 'work' && probe.opening) {
                return response.then(reply => ({...reply, opening: probe.opening}));
            }
            if (operation === 'requestPortionPreviewTranslations') {
                probe.translations.push(payload.visible.map(row => row.index));
            }
            if (operation === 'beginWorkPortion') probe.starts.push(payload);
            if (!['workPreview', 'previewStudyPortion'].includes(operation)) return response;
            return response.then(reply => {
                const result = operation === 'workPreview' ? reply : reply.preview;
                probe.windows.push({payload, result});
                if (!probe.hold) return reply;
                probe.hold = false;
                return new Promise(resolve => { probe.release = () => { probe.release = null; resolve(reply); }; });
            });
        };
        window.__TAURI__ = {...window.__TAURI__, core: {...core, invoke: intercept}};
    """)

    def scrollable():
        return browser.run("""
            const [web, first] = arguments;
            if (web) return document.querySelector('.portion-sheet')?.getBoundingClientRect().toJSON();
            const candidates = [...document.querySelectorAll('flt-semantics[role=group]')]
                .filter(node => node.textContent.includes(first))
                .map(node => node.getBoundingClientRect().toJSON())
                .filter(rect => rect.height >= 130 && rect.width > 180)
                .sort((a, b) => a.height - b.height);
            return candidates[0];
        """, web, source[0]["text"])

    def scroll_to_edge(rect, direction):
        browser.run("""
            const [web, rect, amount] = arguments;
            if (web) {
                const sheet = document.querySelector('.portion-sheet');
                sheet.scrollTop = amount < 0 ? 0 : sheet.scrollHeight;
            } else {
                const x = Math.round((rect.left + rect.right) / 2);
                const y = Math.round((rect.top + rect.bottom) / 2);
                document.elementFromPoint(x, y).dispatchEvent(new WheelEvent('wheel', {
                    clientX: x, clientY: y, deltaY: amount, bubbles: true, composed: true, cancelable: true,
                }));
            }
        """, web, rect, direction * 50_000)

    def row_positions(sentences, rect):
        return browser.run("""
            const [web, rows, rect] = arguments;
            const nodes = web ? [] : [...document.querySelectorAll('flt-semantics')];
            return rows.flatMap(({index, text}) => {
                const element = web ? document.querySelector(`[data-sentence="${index}"]`)
                    : nodes.find(node => node.textContent.trim() === text && !node.querySelector('flt-semantics'));
                const box = element?.getBoundingClientRect();
                return box && box.height && box.bottom > rect.top && box.top < rect.bottom
                    ? [[index, box.top - rect.top]] : [];
            });
        """, web, sentences, rect)

    back = '[data-action="portion-back"]'
    back_label = CATALOG["common.back"]

    def check_discover_return(layout, source):
        click('[data-action="nav-discover"]', CHINESE["discover"])
        opening = 0
        if layout == "wide":
            preview = f'[data-action="discover-preview"][data-preview-kind="work"][data-preview-id="{work["id"]}"]'
            if web:
                browser.run("typologueScrollProbe.opening = arguments[0];", [line["text"] for line in source])
                click(preview, CATALOG["discover.preview_article"].format(title=work["title"]))
            else:
                flutter_discover_result(browser, work["title"], work["sentenceCount"])
            opener = f'#discover-preview-pane {work_action}'
            label = CATALOG["portion.choose"]
            if web:
                opening = wait_for(lambda: browser.run("""
                    const pane = document.querySelector('#discover-preview-pane');
                    pane.scrollTop = pane.scrollHeight;
                    return pane.scrollTop;
                """), "Discover preview scrolls independently")
        else:
            opener = f'.discover-compact-action{work_action}'
            label = CATALOG["portion.total_sentences"].format(count=work["sentenceCount"])
        tab_to(browser, web, opener, label, max_steps=40)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, back, back_label), "focus enters the portion preview")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, opener, label), "Discover focus returns to its original article entry")
        if web and layout == "wide":
            assert browser.run("return document.querySelector(arguments[0]).getAttribute('aria-pressed') === 'true';", preview)
            assert browser.run("return document.querySelector('#discover-preview-pane').scrollTop;") == opening
        assert browser.engine("listPracticeSessions", {}) == sessions
        click('[data-action="nav-practice"]', CHINESE["practice"])

    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", width < 768), "reading layout")
        focus_x11_window(width, height)
        browser.run("typologueScrollProbe.windows.length = 0; typologueScrollProbe.translations.length = 0;")
        click(work_action, work_name)
        initial = wait_for(lambda: browser.run("return typologueScrollProbe.windows[0]?.result;"), "first preview window")
        source = initial["sentences"]
        assert source[0]["index"] == 0 and len(source) <= 36
        if layout == "portrait":
            click('[data-action="portion-bilingual"]', CATALOG["portion.bilingual"], button=False)
        bounds = wait_for(scrollable, "inner source viewport")
        status = portion_range_label(initial["range"]["start"], initial["range"]["end"])
        for direction in (1, -1):
            browser.run("typologueScrollProbe.hold = true;")
            scroll_to_edge(bounds, direction)
            record = wait_for(lambda: browser.run("return typologueScrollProbe.release && typologueScrollProbe.windows.at(-1);"),
                              "ordinary scrolling retrieves the next source window")
            next_source = record["result"]["sentences"]
            assert record["payload"]["start"] == initial["range"]["start"]
            assert record["payload"]["end"] == initial["range"]["end"]
            assert (next_source[0]["index"] - source[0]["index"]) * direction > 0
            assert len(next_source) <= 36
            overlap = {row["index"] for row in next_source}

            def visible_anchor():
                positions = row_positions(source, bounds)
                if not positions or positions[0][0] not in overlap:
                    return None
                return positions if direction > 0 or positions[0][0] == source[0]["index"] else None

            wait_for(visible_anchor, "visible source row before window replacement")
            time.sleep(.22)
            before = wait_for(visible_anchor, "source viewport settled")
            anchor, offset = before[0]
            browser.run("typologueScrollProbe.release();")
            if web:
                wait_for(lambda: browser.run("return Number(document.querySelector('.portion-sentence')?.dataset.sentence) === arguments[0];",
                                             next_source[0]["index"]), "replacement window rendered")
            else:
                time.sleep(.35)
            def retained_anchor():
                positions = dict(row_positions(next_source, bounds))
                return anchor in positions and abs(positions[anchor] - offset) < 3

            try:
                wait_for(retained_anchor, f"source sentence {anchor} stays at its previous offset")
            except RuntimeError as failure:
                raise AssertionError((layout, direction, before, row_positions(next_source, bounds))) from failure
            source = next_source
            if direction == 1:
                time.sleep(.22)
                browser.screenshot(snapshot_dir / f"{frontend}-portion-scroll-{layout}.png")
        if web:
            assert browser.run("return document.querySelector('.portion-range-status').textContent.includes(arguments[0]);", status)
        else:
            assert label_point(browser, status)
        if layout == "portrait":
            translations = browser.run("return typologueScrollProbe.translations;")
            assert translations and all(0 < len(indices) <= 8 for indices in translations), translations
        assert browser.engine("listPracticeSessions", {}) == sessions
        browser.run("typologueScrollProbe.hold = true;")
        scroll_to_edge(bounds, 1)
        wait_for(lambda: browser.run("return !!typologueScrollProbe.release;"), "a window reply is pending during Back")
        tab_to(browser, web, back, back_label)
        browser.keys("\ue007")
        browser.run("typologueScrollProbe.release();")
        if web:
            wait_for(lambda: browser.run("return !document.querySelector('.portion-sheet') && !!document.querySelector('#learning-select');"),
                     "late source response leaves the caller open")
        else:
            wait_for(lambda: label_point(browser, CATALOG["practice.library_title"]), "late source response leaves the caller open")
        wait_for(lambda: has_keyboard_focus(browser, web, work_action, work_name) if web else browser.run("""
            let active = document.activeElement;
            while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
            return !!active?.closest(`flt-semantics[aria-label="${CSS.escape(arguments[0])}"]`);
        """, work_name), "My Practice focus returns to the same work")
        check_discover_return(layout, source)

    browser.run("typologueScrollProbe.windows.length = 0;")
    click(work_action, work_name)
    initial = wait_for(lambda: browser.run("return typologueScrollProbe.windows[0]?.result;"), "new draft before paging")
    assert initial.get("draftId"), initial
    draft = initial["range"]
    status = portion_range_label(draft["start"], draft["end"])
    later = '[data-action="portion-window"][data-later]'
    later_label = CATALOG["portion.next_sentences"]
    tab_to(browser, web, later, later_label, exact=True)

    def keyboard_page(first, focus, label):
        browser.keys("\ue007")
        result = wait_for(lambda: browser.run("""
            const record = typologueScrollProbe.windows.at(-1);
            return record?.result.sentences[0]?.index === arguments[0] ? record.result : null;
        """, first), f"source window begins at {first}")
        wait_for(lambda: has_keyboard_focus(browser, web, focus, label, exact=True), f"keyboard focus returns to {label}")
        assert result["range"] == draft
        return result

    first_later = initial["sentences"][-1]["index"] + 1
    window = keyboard_page(first_later, later, later_label)
    keyboard_page(window["sentences"][-1]["index"] + 1, later, later_label)
    earlier = '[data-action="portion-window"][data-earlier]'
    earlier_label = CATALOG["portion.previous_sentences"]
    tab_to(browser, web, earlier, earlier_label, reverse=True, exact=True)
    keyboard_page(first_later, earlier, earlier_label)
    keyboard_page(0, later, later_label)
    assert browser.engine("listPracticeSessions", {}) == sessions

    # A second client finishes a sentence while the draft is open.
    completed = browser.engine("beginWorkPortion", {**address, "start": 0, "end": 1})
    checkpoint = browser.engine("open", completed)["checkpoint"]
    while not checkpoint["complete"]:
        sequence = checkpoint["sequence"]
        checkpoint = browser.engine("skipWord", {"selection": completed, "sequence": sequence})["checkpoint"]
        assert checkpoint["sequence"] > sequence
    sessions = browser.engine("listPracticeSessions", {})
    browser.run("typologueScrollProbe.starts.length = 0;")
    first_chapter, chapter = [entry for entry in initial["chapters"] if entry.get("title")][:2]
    if web:
        browser.run("""
            const menu = document.querySelector('#portion-chapter');
            menu.value = String(arguments[0]);
            menu.dispatchEvent(new Event('change', {bubbles: true}));
        """, chapter["start"])
    else:
        click('', first_chapter["title"])
        click('', chapter["title"], button=False)
    chapter_window = wait_for(lambda: browser.run("""
        const record = typologueScrollProbe.windows.at(-1);
        return record?.result.sentences[0]?.index === arguments[0] ? record.result : null;
    """, chapter["start"]), "chapter jump after progress change")
    first_row = chapter_window["sentences"][0]
    if web:
        wait_for(lambda: browser.run("""
            const sheet = document.querySelector('.portion-preview[aria-busy=false] .portion-sheet');
            return sheet?.scrollTop === 0 && Number(sheet.querySelector('.portion-sentence').dataset.sentence) === arguments[0];
        """, first_row["index"]), "chapter opens at the first source row")
    else:
        wait_for(lambda: label_point(browser, first_row["text"]) and label_point(browser, status), "new chapter and original range")
    assert browser.engine("listPracticeSessions", {}) == sessions
    begin = '[data-action="portion-begin"]'
    begin_label = CATALOG["portion.begin_study"]
    tab_to(browser, web, begin, begin_label, exact=True)
    browser.keys("\ue007")
    start = wait_for(lambda: browser.run("return typologueScrollProbe.starts[0];"), "first confirmation request")
    assert start["proposalId"] == initial["draftId"], start
    assert {edge: start[edge] for edge in ("start", "end")} == draft
    notice = CATALOG["portion.progress_refreshed"]
    wait_for(lambda: browser.run("return document.querySelector('.portion-progress-refresh')?.textContent === arguments[0];", notice)
             if web else label_point(browser, notice), "stale coverage requires fresh confirmation")
    wait_for(lambda: has_keyboard_focus(browser, web, begin, begin_label, exact=True), "confirmation regains keyboard focus")
    assert browser.engine("listPracticeSessions", {}) == sessions
    browser.keys("\ue007")
    confirmed = wait_for(lambda: browser.run("return typologueScrollProbe.starts[1];"), "fresh confirmation request")
    assert confirmed["proposalId"] != initial["draftId"], confirmed
    assert {edge: confirmed[edge] for edge in ("start", "end")} == draft
    wait_for(lambda: browser.run("return !!document.querySelector('.work-passage');") if web else
             label_point(browser, CHINESE["focus"]), "fresh confirmation opens Study")
    print(f"{frontend}: rolling and explicit windows preserve the source and draft, including confirmation after changed progress", flush=True)


def check_boundary_recommendation(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    address = {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]}
    browser.run("""
        const bridge = window.__TAURI__;
        const invoke = bridge.core.invoke.bind(bridge.core);
        const ready = window.typologueBoundaryResults = new Map();
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            const response = invoke(command, args);
            const request = args?.request;
            if (request?.operation === 'workPreview' && request.payload.suggestionId &&
                request.payload.windowStart != null && request.payload.targetQuantity === 302) {
                return response.then(result => new Promise(resolve => {
                    window.typologueReleaseBoundaryPreview = () => {
                        delete window.typologueReleaseBoundaryPreview;
                        resolve(result);
                    };
                }));
            }
            if (request?.operation !== 'requestStudyBoundaryRecommendation') return response;
            return response.then(result => {
                if (result.state === 'ready') ready.set(request.payload.proposalId, result.range);
                return result;
            });
        }}};
    """)

    def click(selector, label):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            previous = None

            def settled():
                nonlocal previous
                point = label_point(browser, label)
                stable = point if point == previous else None
                previous = point
                return stable

            browser.pointer(*wait_for(settled, "Flutter control " + ascii(label)))

    def wait_range(start, end):
        if is_web:
            selector = f'.portion-preview[data-start="{start}"][data-end="{end}"][aria-busy="false"]'
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), f"boundary {start}:{end}")
        else:
            label = portion_range_label(start, end)
            wait_for(lambda: label_point(browser, label), f"boundary {start}:{end}")

    def replan(target):
        browser.run("window.typologueBoundaryResults.clear();")
        if is_web:
            browser.run("""
                const control = document.querySelector('#portion-target');
                control.value = arguments[0];
                control.dispatchEvent(new Event('change', {bubbles: true}));
            """, str(target))
        else:
            click("", CATALOG["portion.target_characters"])
            wait_for(lambda: browser.run("return document.activeElement instanceof HTMLInputElement;"),
                     "focused Flutter portion target")
            browser.chord("\ue009", "a")
            wait_for(lambda: browser.run("""
                const field = document.activeElement;
                return field.selectionStart === 0 && field.selectionEnd === field.value.length;
            """), "selected Flutter portion target")
            browser.keys(str(target))
            wait_for(lambda: browser.run("return document.activeElement?.value === arguments[0];", str(target)),
                     "edited Flutter portion target")
            click("", CATALOG["portion.apply_target"])
        request = {**address, "targetQuantity": target, "targetUnit": "characters", "preferOver": False}
        deterministic = browser.engine("workPreview", request)
        assert deterministic.get("proposalId"), deterministic
        return {**request, "proposalId": deterministic["proposalId"]}, deterministic["range"]

    def resolved(request):
        return wait_for(
            lambda: browser.run("return window.typologueBoundaryResults.get(arguments[0]) ?? null;", request["proposalId"]),
            "boundary recommendation received by the editor", timeout=10)

    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 820, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        click('[data-action="nav-practice"]', CHINESE["practice"])
        click(f'[data-action="work"][data-work="{work["id"]}"]', CATALOG["portion.open_work"].format(title=work["title"]))
        default = browser.engine("workPreview", address)["range"]
        wait_range(default["start"], default["end"])

        request, deterministic = replan(300)
        wait_range(deterministic["start"], deterministic["end"])
        if is_web:
            browser.run("""
                const target = document.querySelector('#portion-target');
                target.focus();
                target.value = '305';
            """)
        recommended = resolved(request)
        assert recommended["start"] == deterministic["start"] and recommended["end"] != deterministic["end"]
        wait_range(recommended["start"], recommended["end"])
        if is_web:
            assert browser.run("return document.activeElement.id === 'portion-target' && document.activeElement.value === '305';")

        request, deterministic = replan(301)
        wait_range(deterministic["start"], deterministic["end"])
        click('[data-action="portion-adjust"][data-edge="start"][data-step="1"]', CATALOG["portion.start_later"])
        wait_range(deterministic["start"] + 1, deterministic["end"])
        recommended = resolved(request)
        wait_range(deterministic["start"] + 1, deterministic["end"])
        click('[data-action="portion-restore"]', CATALOG["portion.restore_suggestion"])
        wait_range(recommended["start"], recommended["end"])
        browser.screenshot(snapshot_dir / f"{frontend}-portion-recommendation-{layout}.png")

        request, deterministic = replan(302)
        wait_range(deterministic["start"], deterministic["end"])
        recommended = resolved(request)
        assert recommended != deterministic
        wait_for(lambda: browser.run("return !!window.typologueReleaseBoundaryPreview;"),
                 "recommended range validated in the background")
        handle = wait_for(lambda: browser.run("""
            const handle = arguments[0]
                ? document.querySelector('[data-portion-handle="start"]')
                : [...document.querySelectorAll('flt-semantics[aria-label]')]
                    .find(node => node.getAttribute('aria-label').startsWith(arguments[1]));
            const box = handle?.getBoundingClientRect();
            if (!box?.width || !box.height) return null;
            return [Math.round(box.left + box.width / 2), Math.round(box.top + box.height / 2)];
        """, is_web, CATALOG["portion.drag_start"]), "start handle during automatic validation")
        browser.pointer(*handle)
        browser.run("window.typologueReleaseBoundaryPreview();")
        # Leave time for the validated response and the next Flutter frame to update the preview.
        time.sleep(.24)
        wait_range(deterministic["start"], deterministic["end"])
        click('[data-action="portion-restore"]', CATALOG["portion.restore_suggestion"])
        wait_range(recommended["start"], recommended["end"])
    print(f"{frontend} boundary recommendation: retained after edits and handle contact during validation, then restored", flush=True)


def portion_source_position(browser, web, rows, scroll=False):
    return browser.run("""
        const [web, rows, scroll] = arguments;
        const nodes = web ? [] : [...document.querySelectorAll('flt-semantics')];
        const sheet = web ? document.querySelector('.portion-sheet') : nodes.filter(node =>
            node.getAttribute('role') === 'group' && node.textContent.includes(rows[0].text))
            .sort((a, b) => a.offsetHeight - b.offsetHeight)
            .find(node => node.getBoundingClientRect().height > 130);
        if (!sheet) return null;
        const rect = sheet.getBoundingClientRect();
        if (scroll) {
            if (web) return sheet.scrollBy(0, 190);
            const x = Math.round(rect.left + rect.width / 3), y = Math.round(rect.top + rect.height / 2);
            return document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: 190, bubbles: true, cancelable: true,
            }));
        }
        for (const row of rows) {
            const element = web ? sheet.querySelector(`[data-sentence="${row.index}"]`) : nodes.find(node =>
                !node.querySelector('flt-semantics') && node.textContent.trim() === row.text);
            const bounds = element?.getBoundingClientRect();
            if (bounds?.height && bounds.bottom > Math.max(0, rect.top) && bounds.top < Math.min(innerHeight, rect.bottom)) {
                return [row.index, bounds.top - rect.top];
            }
        }
    """, web, rows, scroll)


def check_portion_setup(browser, frontend, snapshot_dir, widescreen_only):
    web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    data = browser.engine("workPreview", {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]})
    sessions = browser.engine("listPracticeSessions", {})
    range_label = portion_range_label(data["range"]["start"], data["range"]["end"] + 1)
    browser.run("""
        const core = window.__TAURI__.core;
        window.portionSetupRequests = [];
        const invoke = (command, args) => {
            const {operation, payload} = args?.request ?? {};
            if (operation !== 'requestPortionPreviewTranslations') return core.invoke(command, args);
            portionSetupRequests.push(payload);
            const {viewId, workId: articleId, revision, parseId, reference, visible} = payload;
            const translations = visible.map(({index}) => ({index, state: 'unavailable', text: null, provenance: null}));
            return Promise.resolve({viewId, articleId, revision, parseId, reference, translations});
        };
        window.__TAURI__ = {...window.__TAURI__, core: {...core, invoke}};
    """)

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def shown(text):
        return browser.run("return document.body.innerText.includes(arguments[0]);", text) if web else label_point(browser, text)

    def source_position(scroll=False):
        return portion_source_position(browser, web, data["sentences"], scroll)

    def restored(saved):
        observed = source_position()
        return shown(range_label) and observed and observed[0] == saved[0] and abs(observed[1] - saved[1]) <= 3

    setup = CATALOG["portion.configure_references"]
    resource = CATALOG["portion.translation_resources"]
    back = CATALOG["common.back"]
    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];", width, height), "portion setup viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        click('[data-action="nav-settings"]', CATALOG["nav.settings"])
        click('[data-action="references"]', CATALOG["settings.reference_languages"], button=False)
        order = browser.run("return JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}').order ?? ['zh-CN', 'en'];")
        for tag, language in (("zh-CN", CHINESE["chinese"]), ("en", CHINESE["english"])):
            remove = f'[data-action="reference-remove"][data-tag="{tag}"]'
            name = CATALOG["settings.reference.remove_language"].format(language=language)
            if tag in order:
                click(remove, name)
                wait_for(lambda: not shown(name), "remove active reference language")
        tab_to(browser, web, '[data-action="save-references"]', CHINESE["save"], exact=True, max_steps=40)
        browser.keys("\ue007")
        wait_for(lambda: browser.run("""
            const order = JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}').order;
            return order && !order.includes('zh-CN') && !order.includes('en');
        """), "save an empty Japanese reference profile")
        click('[data-action="nav-practice"]', CHINESE["practice"])
        click(f'[data-action="work"][data-work="{work["id"]}"]', CATALOG["portion.open_work"].format(title=work["title"]))
        click('[data-action="portion-adjust"][data-edge="end"][data-step="1"]', CATALOG["portion.end_later"])
        wait_for(lambda: shown(range_label), "edited portion range")
        tab_to(browser, web, '[data-action="portion-references"]', setup, reverse=True, max_steps=40)
        source_position(scroll=True)
        wait_for(lambda: (pos := source_position()) and pos[0] > 0, "scroll off the beginning of the source")
        saved = wait_for(source_position, "save the monolingual reading position")
        browser.screenshot(snapshot_dir / f"{frontend}-portion-reference-setup-{layout}.png")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="cancel-references"].icon-button', back), "focus reference settings Back")
        if web:
            choose_web_language(browser, "#reference-add", "zh-CN", confirm=True)
        else:
            flutter_click(browser, CATALOG["settings.reference.add_language"])
            flutter_click(browser, CHINESE["chinese"])
            flutter_click(browser, CATALOG["common.add"], button=True)
        click('[data-action="save-references"]', CHINESE["save"])
        wait_for(lambda: restored(saved), "reference settings preserves the edited range and source position")
        bilingual = CATALOG["portion.bilingual"]
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="portion-bilingual"]', bilingual), "focus bilingual option after configuring references")
        browser.keys("\ue007")
        wait_for(lambda: shown(resource), "bilingual preview offers resources when translation is unavailable")
        tab_to(browser, web, '[data-action="portion-resources"]', resource)
        saved = wait_for(source_position, "save the bilingual reading position")
        requested = browser.run("return portionSetupRequests.length;")
        browser.screenshot(snapshot_dir / f"{frontend}-portion-translation-setup-{layout}.png")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="portion-setup-back"]', back), "focus translation Resources Back")
        wait_for(lambda: shown(CATALOG["storage.title"]), "local resources management")
        browser.keys("\ue007")
        wait_for(lambda: restored(saved), "Resources preserves the edited range and source position")
        wait_for(lambda: browser.run("return portionSetupRequests.length > arguments[0];", requested), "recheck unavailable translations after Resources")
    assert browser.engine("listPracticeSessions", {}) == sessions
    assert all(request["reference"] == "zh-CN" and 1 <= len(request["visible"]) <= 8
               for request in browser.run("return portionSetupRequests;"))
    print(f"{frontend}: reference setup, local resources, preserved range and reading position, and bounded translation retry", flush=True)


PORTION_ACTIVATION_TRANSLATIONS = {
    "zh-CN": "\u672c\u5730\u8bd1\u6587\u5df2\u6062\u590d\u3002",
    "en": "Local translation restored.",
}


def portion_activation_fixture(root):
    import io
    import tarfile

    root.mkdir()
    runner = root / "translate"
    runner.write_text(
        "#!/usr/bin/env python3\n"
        "import json, sys\n"
        "from pathlib import Path\n"
        "if sys.argv[1:] == ['--version']:\n"
        "    print('CTranslate2 smoke fixture'); sys.exit(0)\n"
        "assert sys.argv[1] == '--model' and sys.stdin.read()\n"
        "target = json.loads((Path(sys.argv[2]) / 'config.json').read_text())['fixtureTarget']\n"
        f"print({ascii(PORTION_ACTIVATION_TRANSLATIONS)}[target])\n",
        encoding="ascii",
    )
    runner.chmod(0o700)
    for reference in PORTION_ACTIVATION_TRANSLATIONS:
        direction = f"ja-{reference}"
        payloads = {
            "NOTICE.txt": ("Typologue CTranslate2 sentence translation model v1\n"
                           f"Title Portion translation {direction}\nDirection {direction}\n").encode("ascii"),
            "LICENSE.txt": b"Typologue test fixture.\n",
            "config.json": json.dumps({"fixtureTarget": reference}).encode("ascii"),
            "model.bin": b"test model",
            "source.spm": b"test source tokenizer",
            "target.spm": b"test target tokenizer",
            "shared_vocabulary.json": b'["<unk>"]',
        }
        payloads["SHA256SUMS"] = "".join(f"{hashlib.sha256(data).hexdigest()}  {name}\n"
                                        for name, data in payloads.items()).encode("ascii")
        with tarfile.open(root / f"{direction}.tar", "w", format=tarfile.USTAR_FORMAT) as archive:
            for name, data in payloads.items():
                header = tarfile.TarInfo(f"translation/{name}")
                header.size = len(data)
                archive.addfile(header, io.BytesIO(data))
    return runner


def check_portion_activation(browser, binary, frontend, snapshot_dir, widescreen_only, fixture):
    web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    address = {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]}

    def shown(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def translated(reference):
        expected = PORTION_ACTIVATION_TRANSLATIONS[reference]
        if not web:
            return label_point(browser, expected)
        return browser.run("""
            const sheet = document.querySelector('.portion-sheet');
            if (!sheet) return false;
            const bounds = sheet.getBoundingClientRect();
            return [...sheet.querySelectorAll('[data-portion-translation] p[lang]')].some(row => {
                const rect = row.getBoundingClientRect();
                return row.lang === arguments[0] && row.textContent === arguments[1] &&
                    rect.top >= Math.max(0, bounds.top) && rect.bottom <= Math.min(innerHeight, bounds.bottom);
            });
        """, reference, expected)

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def reopen(width, height):
        browser.close()
        browser.launch(binary)
        wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "relaunched resource bridge")
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];", width, height),
                 "relaunched portion viewport")

    layouts = [(1320, 880, "wide", "zh-CN")]
    if not widescreen_only:
        layouts.append((430, 920, "portrait", "en"))
    for width, height, layout, reference in layouts:
        completed = None
        if layout == "portrait":
            selected = browser.engine("beginWorkPortion", {**address, "start": 0, "end": 1})
            run_id = "portion-activation-completion"
            study = browser.engine("beginPractice", {"selection": selected, "sessionId": run_id, "inputProfile": {}})
            sentence = study["lesson"]["sentences"][0]
            keys = (study.get("inputKeys") or [[unit["keys"] for unit in sentence["units"]]])[0]
            first_unit = study["checkpoint"]["unit"]
            answer = "".join(unit[0] for unit in keys[first_unit:] if unit)
            partial = browser.engine("input", {"selection": selected, "sequence": study["checkpoint"]["sequence"],
                                               "key": answer[0]})["checkpoint"]
            assert partial["typed"] == answer[0] and not partial["complete"], partial
            reopen(width, height)
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];", width, height),
                 "portion activation viewport")
        click('[data-action="nav-practice"]', CATALOG["nav.practice"])
        if layout == "portrait":
            resume = CATALOG["portion.resume_range"].format(title=work["title"], range=portion_range_label(0, 1))
            click(f'[data-action="resume-portion"][data-portion="{selected["lessonId"]}"]', resume)
            wait_for(lambda: shown(CHINESE["focus"]), "resume the first portion before completing it")
            browser.keys(answer[1:])
            wait_for(lambda: shown(CATALOG["review.portion_complete"]), "complete the first portion")
            completed = browser.engine("resumePractice", {"sessionId": run_id})["checkpoint"]
            assert completed["complete"], completed
            tab_to(browser, web, '[data-action="portion-next"]', CATALOG["review.choose_next_portion"])
            browser.keys("\ue007")
        else:
            click(f'[data-action="work"][data-work="{work["id"]}"]', CATALOG["portion.open_work"].format(title=work["title"]))
        sessions = browser.engine("listPracticeSessions", {})
        request = {**address, "nextUnread": completed is not None}
        initial = browser.engine("workPreview", request)
        first = initial["sentences"][-1]["index"] + 1
        window = browser.engine("workPreview", {**request, "windowStart": first})
        edited = portion_range_label(initial["range"]["start"] + 1, initial["range"]["end"] + 1)
        wait_for(lambda: shown(portion_range_label(initial["range"]["start"], initial["range"]["end"])), "initial preview")
        click('[data-action="portion-adjust"][data-edge="end"][data-step="1"]', CATALOG["portion.end_later"])
        wait_for(lambda: shown(portion_range_label(initial["range"]["start"], initial["range"]["end"] + 1)), "expanded range")
        click('[data-action="portion-adjust"][data-edge="start"][data-step="1"]', CATALOG["portion.start_later"])
        wait_for(lambda: shown(edited), "both edited endpoints")
        tab_to(browser, web, '[data-action="portion-window"][data-later]', CATALOG["portion.next_sentences"], exact=True)
        browser.keys("\ue007")
        wait_for(lambda: shown(window["sentences"][0]["text"]), "second source window")
        click('[data-action="portion-bilingual"]', CATALOG["portion.bilingual"], button=False)
        if reference == "en":
            click('[data-action="portion-language"]', CATALOG["portion.choose_translation_language"])
            click('[data-action="portion-language-choice"][data-reference="en"]', CHINESE["english"], button=False)
        resource = CATALOG["portion.translation_resources"]
        wait_for(lambda: shown(resource), "the missing translation direction offers Resources")
        tab_to(browser, web, '[data-action="portion-resources"]', resource)
        portion_source_position(browser, web, window["sentences"], scroll=True)
        saved = wait_for(lambda: (pos := portion_source_position(browser, web, window["sentences"]))
                         and pos[0] > first and pos, "reading offset inside the second source window")
        browser.keys("\ue007")
        wait_for(lambda: shown(CATALOG["resources.title"]), "the portion's Resources page")
        tab_to(browser, web, '[data-action="resource-choose"][data-study-focus="resource-choose"]',
               CATALOG["resource_import.title"], exact=True, max_steps=50)
        browser.keys("\ue007")
        use_x11_file_picker(CATALOG["resource_import.choose_file"], fixture / f"ja-{reference}.tar")
        focus_x11_window(width, height)
        wait_for(lambda: shown(CATALOG["resource_import.estimated_installed"]), "verified translation archive")
        tab_to(browser, web, '[data-action="resource-install"]', CATALOG["common.import"], exact=True, max_steps=50)
        browser.keys("\ue007")
        wait_for(lambda: shown(CATALOG["resource_import.complete"]), "installed fixture translation model")
        release = next(entry for entry in browser.engine("getStorageOverview")["entries"]
                       if entry.get("details", {}).get("direction") == f"ja-{reference}" and entry.get("modelRelease"))
        assert release["modelRelease"]["selected"] and not release["modelRelease"]["running"], release
        if layout == "wide":
            activate = '[data-action="resource-activate"]'
            activation_name = CATALOG["resource_import.model_restart"]
        else:
            click('[data-action="resource-cancel"]', CATALOG["common.done"])
            manage = CATALOG["storage.manage_named"].format(name=release["title"])
            tab_to(browser, web, f'[data-action="storage-detail"][data-entry="{release["id"]}"]', manage, max_steps=55)
            browser.keys("\ue007")
            activate = '[data-action="resource-restart"]'
            activation_name = CATALOG["resources.model_restart_app"]
        # Let WebDriver own the process relaunch while the app executes its normal activation handler.
        browser.run("""
            const core = window.__TAURI__.core;
            window.__TAURI__ = {...window.__TAURI__, core: {...core, invoke(command, args) {
                if (command !== 'activate_imported_resource') return core.invoke(command, args);
                window.portionActivationRequested = true;
                return Promise.resolve();
            }}};
        """)
        tab_to(browser, web, activate, activation_name, exact=True, max_steps=50)
        browser.keys("\ue007")
        wait_for(lambda: browser.run("return window.portionActivationRequested;"), "native model activation requested")
        reopen(width, height)
        assert any(entry["id"] == release["id"] and entry["modelRelease"]["running"]
                   for entry in browser.engine("getStorageOverview")["entries"])
        wait_for(lambda: shown(edited) and translated(reference),
                 "automatically returned to the edited bilingual draft with a newly translated sentence")

        def anchor_restored():
            observed = portion_source_position(browser, web, window["sentences"])
            return observed and observed[0] == saved[0] and abs(observed[1] - saved[1]) <= 3

        wait_for(anchor_restored, "same visible sentence and reading offset after resource activation")
        if web:
            assert browser.run("return document.querySelector('[data-action=portion-bilingual]').getAttribute('aria-pressed') === 'true';")
        browser.screenshot(snapshot_dir / f"{frontend}-portion-translation-restored-{layout}.png")
        if completed:
            click('[data-action="portion-back"]', CATALOG["common.back"])
            wait_for(lambda: shown(CATALOG["review.portion_complete"]), "Back reopens the originating completion")
            assert browser.engine("resumePractice", {"sessionId": run_id})["checkpoint"] == completed
        assert browser.engine("listPracticeSessions", {}) == sessions

    reopen(width, height)
    wait_for(lambda: shown(CATALOG["practice.library_title"]), "completed activation handoff is consumed")
    assert not shown(edited)
    print(f"{frontend}: restored edited bilingual draft and source offset after managed translation activation", flush=True)


def check_bilingual(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    work_button = CATALOG["portion.open_work"].format(title=work["title"])
    browser.run("""
        const bridge = window.__TAURI__;
        const invoke = bridge.core.invoke.bind(bridge.core);
        window.portionTranslationTrace = [];
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            const request = args?.request;
            if (request?.operation === 'requestPortionPreviewTranslations' ||
                request?.operation === 'releasePortionPreviewTranslations') {
                portionTranslationTrace.push(request);
            }
            return invoke(command, args);
        }}};
    """)

    def click(selector, label):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            previous = None

            def settled():
                nonlocal previous
                point = label_point(browser, label)
                stable = point if point == previous else None
                previous = point
                return stable

            browser.pointer(*wait_for(settled, "Flutter control " + ascii(label)))

    def translated(text):
        if is_web:
            return browser.run("return document.querySelector('.portion-sheet')?.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 820, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        browser.run("portionTranslationTrace.length = 0;")
        click('[data-action="nav-practice"]', CHINESE["practice"])
        click('[data-action="work"][data-work="soseki-i-am-a-cat"]', work_button)
        click('[data-action="portion-bilingual"]', CATALOG["portion.bilingual"])
        wait_for(lambda: translated("\u6211\u662f\u4e00\u53ea\u732b\u3002"), "Chinese source-aligned translation")
        if is_web:
            assert browser.run("return getComputedStyle(document.querySelector('.portion-sentence')).display === 'grid';") == (layout == "wide")
            before = browser.run("const p = document.querySelector('.portion-preview'); return [p.dataset.start, p.dataset.end];")
        browser.screenshot(snapshot_dir / f"{frontend}-portion-bilingual-{layout}.png")
        click('[data-action="portion-language"]', CATALOG["portion.choose_translation_language"])
        if not is_web:
            wait_for(lambda: label_point(browser, CATALOG["common.cancel"]), "reference-language picker")
        browser.screenshot(snapshot_dir / f"{frontend}-portion-reference-{layout}.png")
        click('[data-action="portion-language-choice"][data-reference="en"]', CHINESE["english"])
        wait_for(lambda: translated("I am a cat."), "English source-aligned translation")
        if is_web:
            assert browser.run("const p = document.querySelector('.portion-preview'); return [p.dataset.start, p.dataset.end];") == before
        click('[data-action="portion-monolingual"]', CATALOG["portion.single_language"])
        wait_for(lambda: not translated("I am a cat."), "source-only view")
        def released_views():
            trace = browser.run("return portionTranslationTrace;")
            windows = [item["payload"] for item in trace
                       if item["operation"] == "requestPortionPreviewTranslations"]
            releases = {item["payload"]["viewId"] for item in trace
                        if item["operation"] == "releasePortionPreviewTranslations"}
            return windows if windows and all(window["viewId"] in releases for window in windows) else None

        windows = wait_for(released_views, "release both reference-language views")
        for window in windows:
            assert window["parseId"] and window["workId"] == work["id"] and window["revision"] == work["revision"]
            assert 1 <= len(window["visible"]) <= 8
        chinese = {window["viewId"] for window in windows if window["reference"] == "zh-CN"}
        english = {window["viewId"] for window in windows if window["reference"] == "en"}
        assert chinese and english and chinese.isdisjoint(english)
    print(f"{frontend} bilingual portions: source alignment, language chooser and restoration", flush=True)


def flutter_discover_result_point(browser, title, sentence_count, compact=False):
    label = CATALOG["discover.open_article_named" if compact else "discover.preview_article"].format(title=title)
    count = CATALOG["portion.total_sentences"].format(count=sentence_count)
    return browser.run("""
        const [count, label] = arguments;
        const row = [...document.querySelectorAll('flt-semantics[role="button"]')].find(node => {
            const name = node.getAttribute('aria-label') || node.textContent;
            return name.includes(count) && name.includes(label);
        });
        if (!row) return null;
        const rect = row.getBoundingClientRect();
        return rect.height && rect.bottom <= innerHeight
            ? [Math.round(rect.left + rect.width / 2), Math.round(rect.top + rect.height / 2)] : null;
    """, count, label)


def flutter_discover_result(browser, title, sentence_count):
    browser.pointer(*wait_for(lambda: flutter_discover_result_point(browser, title, sentence_count), "Flutter preview card"))


def offline_copy_curl(root, *, html=None):
    root.mkdir()
    curl = root / "curl"
    curl.write_text(
        "#!/usr/bin/env python3\n"
        "from pathlib import Path\nimport sys\n"
        "root = Path(__file__).resolve().parent\n"
        "assert sys.argv[-1] in {'https://192.0.43.8/moby-dick', 'https://192.0.43.8/typee', 'https://192.0.43.8/feed'}\n"
        "with (root / 'requests').open('a') as log: print(sys.argv[-1], file=log)\n"
        "if (root / 'denied').exists():\n"
        "    status = '401 Unauthorized' if sys.argv[-1].endswith('/feed') else '403 Forbidden'\n"
        "    sys.stdout.buffer.write(f'HTTP/1.1 {status}\\r\\n\\r\\n'.encode('ascii'))\n"
        "elif (root / 'unavailable').exists():\n"
        "    sys.stdout.buffer.write(b'HTTP/1.1 503 Unavailable\\r\\n\\r\\n')\n"
        "else:\n"
        "    page = root / sys.argv[-1].split('/')[-1]\n"
        "    html = page.with_suffix('.html')\n"
        "    if html.exists():\n"
        "        response_type, page = b'text/html', html\n"
        "    else:\n"
        "        response_type = b'text/plain'\n"
        "    sys.stdout.buffer.write(b'HTTP/1.1 200 OK\\r\\nContent-Type: ' + response_type + b'\\r\\n\\r\\n')\n"
        "    sys.stdout.buffer.write(page.read_bytes())\n",
        encoding="utf-8",
    )
    curl.chmod(0o755)
    (root / "moby-dick").write_text("Call me Ishmael.", encoding="utf-8")
    (root / "typee").write_text("Six months at sea!", encoding="utf-8")
    if html is not None:
        (root / "moby-dick.html").write_text(html, encoding="utf-8")
    return str(root) + os.pathsep + os.environ["PATH"]


STRUCTURED_ARTICLE_URL = "https://192.0.43.8/moby-dick"
STRUCTURED_ARTICLE_TITLE = "Moby-Dick"
STRUCTURED_ARTICLE_AUTHOR = "Herman Melville"
STRUCTURED_ARTICLE_OPENING = "Call me Ishmael."


def structured_article_curl(root):
    metadata = {
        "@context": "https://schema.org",
        "@graph": [
            {"@type": "Article", "@id": "https://192.0.43.8/pride-and-prejudice",
             "headline": "Pride and Prejudice", "author": "Jane Austen"},
            {"@type": "WebPage", "@id": "#page", "url": STRUCTURED_ARTICLE_URL,
             "mainEntity": {"@id": "#moby-dick"}},
            {"@type": "NewsArticle", "@id": "#moby-dick", "headline": STRUCTURED_ARTICLE_TITLE,
             "author": {"@id": "#herman-melville"}},
            {"@type": "Person", "@id": "#herman-melville", "name": STRUCTURED_ARTICLE_AUTHOR},
        ],
    }
    html = (
        '<!doctype html><html><head><title>Public-domain library</title>'
        f'<script type="application/ld+json">{json.dumps(metadata)}</script>'
        f'</head><body><main><article><h1>{STRUCTURED_ARTICLE_TITLE}</h1>'
        f'<p>{STRUCTURED_ARTICLE_OPENING}</p></article></main></body></html>'
    )
    return offline_copy_curl(root, html=html)


def check_structured_article(browser, frontend, snapshots, widescreen_only, temp, binary):
    web = frontend == "web"
    root = temp / "structured-https"
    title = STRUCTURED_ARTICLE_TITLE
    author = STRUCTURED_ARTICLE_AUTHOR
    opening = STRUCTURED_ARTICLE_OPENING
    url = STRUCTURED_ARTICLE_URL
    before = browser.engine("listPracticeSessions", {})
    imported = browser.engine("importArticle", {
        "requestId": "structured-article-smoke", "language": "en",
        "source": {"kind": "url", "url": url},
    })
    article_id = imported["articleId"]
    article = browser.engine("loadArticle", {"articleId": article_id})
    source = article["lesson"]["title"], article["lesson"]["author"], article["body"]
    assert source == (title, author, opening), source
    (root / "unavailable").touch()
    browser.run("""
        const saved = JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}');
        saved.target = 'en';
        localStorage.setItem('study-preferences-v1', JSON.stringify(saved));
    """)
    browser.close()
    browser.launch(binary)
    wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "offline Tauri bridge")

    def click(selector, label, *, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;",
                                         selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def capture(view, layout):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-structured-article-{view}-{layout}.png")

    sizes = [(1320, 880, "wide")]
    if not widescreen_only:
        sizes.append((430, 920, "portrait"))
    click('[data-action="nav-discover"]', CATALOG["nav.discover"])
    click('#discover-query', CATALOG["discover.search_or_url"])
    wait_for(lambda: browser.run("return document.activeElement instanceof HTMLInputElement;"),
             "Discover search editor")
    browser.keys(title)
    wait_for(lambda: browser.run("return document.activeElement?.value === arguments[0];", title),
             "the full search text is visible")
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "Discover viewport")
        if os.environ.get("DISPLAY"):
            focus_x11_window(width, height)
        card = f'[data-action="discover-preview"][data-preview-id="{article_id}"]'
        card_label = CATALOG["discover.preview_article" if layout == "wide" else "discover.open_article_named"].format(title=title)
        if web:
            wait_for(lambda: browser.run("""
                const [selector, title, author, opening] = arguments;
                const card = document.querySelector(selector)?.closest('article');
                return document.querySelectorAll('.discover-card').length === 1 &&
                    card?.querySelector('h2')?.textContent === title &&
                    card.innerText.includes(author) && card.innerText.includes(opening);
            """, card, title, author, opening), "saved Discover title, author and opening")
        else:
            wait_for(lambda: label_point(browser, card_label, button=True) and label_point(browser, author),
                     "saved Discover title and author")
        capture("discover", layout)
        if layout == "wide":
            click(card, card_label, button=True)
            click('#discover-preview-pane [data-action="lesson"]', CATALOG["practice.begin"], button=True)
        else:
            click(f'[data-action="lesson"][data-lesson="{article_id}"]', card_label, button=True)

        if web:
            wait_for(lambda: browser.run("""
                const [title, author, opening, url] = arguments;
                const header = document.querySelector('.overview-title');
                return header?.querySelector('h2')?.textContent === title &&
                    header.innerText.includes(author) &&
                    header.querySelector('a')?.href === url &&
                    document.querySelector('.overview-passage')?.innerText.includes(opening);
            """, title, author, opening, url), "saved Overview title, byline, source URL and opening")
        else:
            wait_for(lambda: all(label_point(browser, item) for item in
                                 (CATALOG["article.overview"], title, author, opening)),
                     "saved Overview title, byline and opening")
        capture("overview", layout)
        click('[data-action="overview-back"]', CATALOG["common.back"], button=True)

    reopened = browser.engine("loadArticle", {"articleId": article_id})
    assert reopened == article, reopened
    assert (root / "requests").read_text(encoding="ascii").splitlines() == [url]
    assert browser.engine("listPracticeSessions", {}) == before
    print(f"{frontend}: structured headline and credited author stay visible in Discover and Overview after offline relaunch", flush=True)


def check_offline_article_copies(browser, frontend, snapshots, widescreen_only, temp):
    web = frontend == "web"
    root = temp / "offline-https"
    title = "Moby-Dick"
    publisher = "Project Gutenberg"
    feed = browser.engine("saveFeed", {"name": publisher, "url": "https://192.0.43.8/feed",
                                        "language": "en", "enabled": True})
    item_id = "e" * 64
    item = {"sourceId": feed["id"], "itemId": item_id, "language": "en", "title": title,
            "url": "https://192.0.43.8/moby-dick", "publishedAt": None, "externalId": "moby-dick"}

    def put_headline():
        with sqlite3.connect(temp / "study" / "study.sqlite3") as db:
            db.execute("INSERT OR REPLACE INTO feed_previews(source, item, language, position, value) VALUES (?, ?, 'en', 0, ?)",
                       (feed["id"], item_id, json.dumps(item)))

    older_title = "A Tale of Two Cities"
    browser.engine("importArticle", {
        "requestId": "earlier-import-order", "language": "en", "title": older_title,
        "source": {"kind": "text", "text": "It was the best of times, it was the worst of times."},
    })
    put_headline()
    (root / "denied").touch()
    restricted = browser.engine("refreshFeeds", {"sourceIds": [feed["id"]]})
    (root / "denied").unlink()
    assert restricted["items"] == [item]
    failure = restricted["statuses"][0]["error"]
    assert failure["code"] == "public_access_denied" and not failure["retryable"]
    article = browser.engine("importArticle", {"requestId": "offline-article", "language": "en", "title": title,
                             "source": {"kind": "feed", "sourceId": feed["id"], "itemId": item_id}})
    protected = browser.engine("importArticle", {"requestId": "protected-article", "language": "en", "title": "Typee",
                               "source": {"kind": "url", "url": "https://192.0.43.8/typee"}})
    browser.engine("open", protected["selection"])
    sessions = browser.engine("listPracticeSessions", {})
    id_ = article["articleId"]
    settings = browser.engine("getStudyPreferences", {"language": "en"})
    browser.engine("updateStudyPreferences", {
        "scope": "en", "expectedVersion": settings["version"],
        "changes": {"referenceLanguages": ["zh-CN"]},
    })
    browser.run("""
        const saved = JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}');
        saved.target = 'en';
        localStorage.setItem('study-preferences-v1', JSON.stringify(saved));
        setTimeout(() => location.reload(), 80);
    """)
    time.sleep(.5)

    def available(selector, label):
        return browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector) if web else label_point(browser, label)

    def focus(selector, label):
        wait_for(lambda: available(selector, label), label)
        tab_to(browser, web, selector, label, max_steps=48)

    def discover():
        if web:
            wait_for(lambda: available('[data-action="nav-discover"]', CATALOG['nav.discover']), "Discover navigation")
            browser.click('[data-action="nav-discover"]')
        else:
            flutter_click(browser, CATALOG['nav.discover'], button=True)

    def request_count():
        return (root / "requests").read_text().count("/moby-dick")

    def saved_order_preserved():
        return browser.run("""
            const wanted = ['Typee', ...arguments];
            return [...document.querySelectorAll('.discover-card h2')]
                .map(node => node.textContent).filter(text => wanted.includes(text))
                .join('|') === wanted.join('|');
        """, title, older_title)

    manage = f'[data-action="offline-remove"][data-article="{id_}"]'
    manage_label = CATALOG['discover.offline.manage_named'].format(title=title)
    download = f'[data-action="offline-download"][data-article="{id_}"]'
    download_label = CATALOG['discover.offline.download_named'].format(title=title)
    cancel = '[data-offline-confirm] [data-action="offline-cancel"]'
    confirm = '[data-offline-confirm] [data-action="offline-confirm"]'
    revision = article['revision']
    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "offline article viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        discover()
        requests = request_count()
        focus(manage, manage_label)
        if web:
            assert saved_order_preserved()
        browser.keys("\ue007")
        wait_for(lambda: available(confirm, CATALOG['discover.offline.remove']) if web else
                 label_point(browser, CATALOG['discover.offline.remove'], button=True), "removal confirmation")
        wait_for(lambda: has_keyboard_focus(browser, web, cancel, CATALOG['common.cancel']), "Cancel gets the initial focus")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-offline-copy-confirm-{layout}.png")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, manage, manage_label), "Cancel restores the managing control")
        assert browser.engine("offlineArticleCopyStatus", {"articleId": id_, "revision": revision})['available']

        browser.keys("\ue007")
        focus(confirm, CATALOG['discover.offline.remove'])
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, download, download_label), "focus download after removing the copy")
        if web:
            assert saved_order_preserved()
        assert request_count() == requests
        assert browser.engine("listRemovedArticleCopies") == [next(row for row in browser.engine("library")["removedArticleCopies"] if row['articleId'] == id_)]
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-offline-copy-removed-{layout}.png")
        put_headline()
        discover()
        focus(download, download_label)
        if web:
            assert browser.run("return [...document.querySelectorAll('.discover-card h2')].filter(e => e.textContent === arguments[0]).length;", title) == 1
        (root / "unavailable").touch()
        browser.keys("\ue007")
        wait_for(lambda: available('.discover-removed-copy [role="alert"]', CATALOG['discover.offline.download_failed']), "retryable download failure")
        assert browser.engine("listRemovedArticleCopies")[0]['revision'] == revision
        (root / "unavailable").unlink()
        focus(download, download_label)
        (root / "denied").touch()
        browser.keys("\ue007")
        wait_for(lambda: available('.discover-removed-copy a', CATALOG['import.article.open_publisher']),
                 "publisher link after denied offline download")
        if web:
            assert browser.run("""
                const card = document.querySelector('.discover-removed-copy');
                return card.querySelector('[role="alert"]').textContent === arguments[0] &&
                    card.querySelector('a').href === arguments[1];
            """, CATALOG['import.article.access_denied'], item['url'])
        else:
            assert label_point(browser, CATALOG['import.article.access_denied'])
        assert browser.engine("listRemovedArticleCopies")[0]['revision'] == revision
        browser.screenshot(snapshots / f"{frontend}-offline-copy-access-denied-{layout}.png")
        (root / "denied").unlink()
        if layout == "portrait":
            (root / "moby-dick").write_text("There now is your insular city of the Manhattoes.", encoding="utf-8")
            revision += 1
        focus(download, download_label)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, manage, manage_label), "focus article controls after download")
        if web:
            assert saved_order_preserved()
        assert not browser.engine("listRemovedArticleCopies")
        assert browser.engine("loadArticle", {"articleId": id_})['revision'] == revision
        assert request_count() == requests + 3

    pasted = "Pride and Prejudice"
    browser.engine("importArticle", {
        "requestId": "custom-source-text", "language": "en", "title": pasted,
        "source": {"kind": "text", "text": ("It is a truth universally acknowledged, that a single man "
                                           "in possession of a good fortune, must be in want of a wife.")},
    })
    discover()
    custom = CATALOG['discover.source.custom_imports']
    if web:
        browser.click('[data-action="discover-filter"]')
        browser.click('.discover-filter-dialog button[value="source:local:imports"]')
        wait_for(lambda: browser.run("""
            const titles = [...document.querySelectorAll('.discover-card h2')].map(node => node.textContent);
            return titles.length === 3 && titles.includes(arguments[0])
                && titles.includes(arguments[1]) && titles.includes('Typee');
        """, pasted, older_title), "custom source groups paste and URL imports")
    else:
        flutter_click(browser, CATALOG['discover.all_sources'], button=True)
        flutter_click(browser, custom)
        wait_for(lambda: label_point(browser, pasted) and label_point(browser, 'Typee')
                 and not label_point(browser, title), "custom source groups paste and URL imports")
    protected_control = f'[data-action="offline-remove"][data-article="{protected["articleId"]}"]'
    focus(protected_control, CATALOG['discover.offline.manage_named'].format(title="Typee"))
    browser.keys("\ue007")
    wait_for(lambda: available('[data-offline-confirm] [role="status"]', CATALOG['discover.offline.protected']) and
             (not web or browser.run('return document.querySelector("[data-offline-confirm] [role=status]").textContent === arguments[0];',
                                     CATALOG['discover.offline.protected'])), "protected article")
    if web:
        assert not available(confirm, CATALOG['discover.offline.remove'])
    else:
        assert not label_point(browser, CATALOG['discover.offline.remove'], button=True)
    assert browser.engine("listPracticeSessions", {}) == sessions
    print(f"{frontend}: confirmed removal, protected reading, custom imports, deduplicated feed, and failed, matching and changed downloads", flush=True)


def check_discover_summary(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    speaker = '[data-action="discover-speak-summary"]'
    name = CATALOG["a11y.read_summary"]
    before = browser.engine("listPracticeSessions", {})
    library = browser.engine("library")
    entries = {item["id"]: item for item in library["lessons"] + library["works"] if not item.get("historical")}

    def click(selector, label, button=True):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;",
                                         selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def select(article):
        entry = entries[article]
        label = CATALOG["discover.preview_article"].format(title=entry["title"])
        if is_web:
            click(f'[data-action="discover-preview"][data-preview-id="{article}"]', label)
            return
        flutter_discover_result(browser, entry["title"], entry["sentenceCount"])

    def visible_summary_speaker():
        if is_web:
            return browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", speaker)
        return label_point(browser, name, button=True)

    def exact_clip(article):
        return browser.engine("speakOverview", {
            "selection": {"trackId": "ja-zh-CN", "lessonId": article, "revision": 1},
            "part": "summary",
        })

    def list_shows_length(article, narrow=False):
        details = next(item for item in browser.engine("listDiscoverDetails", {
            "language": "ja", "unit": "characters",
        }) if item["articleId"] == article)
        count = CATALOG["portion.character_count"].format(count=details["characters"])
        forecast = details["estimate"]
        low, high = forecast["minMinutes"], forecast["maxMinutes"]
        if low >= 60:
            low, high = low // 60, (high + 59) // 60
            template = CATALOG["discover.estimated_hours" if low == high else "discover.estimated_hour_range"]
            estimate = template.replace("{hours, number}", str(low))
        else:
            template = CATALOG["settings.daily.estimated_minutes" if low == high else "settings.daily.estimated_minute_range"]
            estimate = template.replace("{minutes, number}", str(low))
        estimate = estimate.replace("{min, number}", str(low)).replace("{max, number}", str(high))

        def visible():
            if is_web:
                return browser.run("""
                    const [id, count, estimate] = arguments;
                    const button = document.querySelector(`[data-preview-id="${id}"]`);
                    const row = button?.closest('.discover-card');
                    return row && [...row.querySelectorAll('.discover-meta span')].some(node =>
                        node.textContent === count && node.getClientRects().length) &&
                        row.textContent.includes(estimate);
                """, article, count, estimate)
            return label_point(browser, count) and label_point(browser, estimate)

        wait_for(visible, f"Discover list length for {article}")
        if narrow:
            browser.screenshot(snapshot_dir / f"{frontend}-discover-length-portrait.png")

    browser.run("""
        const originalPlay = HTMLMediaElement.prototype.play;
        const originalPause = HTMLMediaElement.prototype.pause;
        const core = window.__TAURI__.core;
        const invoke = core.invoke.bind(core);
        const probe = window.typologueDiscoverSpeech = {requests: [], paused: []};
        const intercept = (command, args) => {
            const {operation, payload} = args?.request ?? {};
            const next = invoke(command, args);
            if (operation !== 'discoverPreview' || payload?.articleId !== probe.holdArticle) return next;
            probe.holdArticle = null;
            return next.then(reply => new Promise(resolve => {
                probe.release = () => {
                    probe.release = null;
                    resolve(reply);
                };
            }));
        };
        window.__TAURI__ = {...window.__TAURI__, core: {...core, invoke: intercept}};
        HTMLMediaElement.prototype.play = function (...args) {
            if (!this.src.startsWith('data:audio/wav;base64,UklGR')) return originalPlay.apply(this, args);
            probe.requests.push(this.src);
            return Promise.resolve();
        };
        HTMLMediaElement.prototype.pause = function (...args) {
            if (probe.requests.includes(this.src)) probe.paused.push(this.src);
            return originalPause.apply(this, args);
        };
    """)
    click('[data-action="nav-discover"]', CATALOG["nav.discover"], button=False)
    first = "soseki-cat-opening"
    second = "irodori-greetings"
    list_shows_length(first)
    declared_opening = next(item["opening"] for item in browser.engine("listDiscoverDetails", {
        "language": "ja", "unit": "characters",
    }) if item["articleId"] == first)

    def card_point(article):
        if is_web:
            return browser.run("""
                const card = document.querySelector(`[data-preview-id="${arguments[0]}"]`)?.closest('.discover-card');
                if (!card) return null;
                const r = card.getBoundingClientRect();
                return [Math.round(r.left + r.width / 2), Math.round(r.top + r.height / 2)];
            """, article)
        item = entries[article]
        return flutter_discover_result_point(browser, item["title"], item["sentenceCount"])

    one = wait_for(lambda: card_point(first), "first wide card")
    two = wait_for(lambda: card_point(second), "second wide card")
    assert two[0] > one[0] + 120 and abs(two[1] - one[1]) <= 28, (one, two)
    wait_for(lambda: browser.run("return [...document.querySelectorAll('.discover-card-opening')].some(p => p.textContent === arguments[0]);",
                                 declared_opening) if is_web else label_point(browser, declared_opening), "opening on the Discover card")
    browser.screenshot(snapshot_dir / f"{frontend}-discover-grid-wide.png")
    first_clip, second_clip = exact_clip(first), exact_clip(second)
    assert first_clip != second_clip
    focus_x11_window(1320, 880)
    browser.run("typologueDiscoverSpeech.holdArticle = arguments[0];", first)
    select(first)
    wait_for(lambda: browser.run("return !!typologueDiscoverSpeech.release;"), "held Discover preview")
    opener = f'#discover-preview-pane [data-action="lesson"][data-lesson="{first}"]'
    tab_to(browser, is_web, opener, CATALOG["practice.begin"], max_steps=40)
    browser.run("typologueDiscoverSpeech.release();")
    wait_for(visible_summary_speaker, "editorial summary speaker")
    assert has_keyboard_focus(browser, is_web, opener, CATALOG["practice.begin"]), browser.run("""
        return document.activeElement.outerHTML;
    """)
    if is_web:
        assert browser.run("""
            const button = document.querySelector(arguments[0]);
            const rect = button.getBoundingClientRect();
            return rect.width >= 48 && rect.height >= 48 && button.getAttribute('aria-label') === arguments[1]
                && button.getAttribute('data-tooltip') === arguments[1] && !!button.closest('.discover-summary');
        """, speaker, name)
    time.sleep(.22)
    browser.screenshot(snapshot_dir / f"{frontend}-discover-wide.png")
    browser.keys("\ue007")
    overview_back = '[data-action="overview-back"]'
    wait_for(lambda: has_keyboard_focus(browser, is_web, overview_back, CATALOG["common.back"]),
             "the retained action opens the article overview")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, opener, CATALOG["practice.begin"]),
             "Back restores the preview action")
    click(speaker, name)
    wait_for(lambda: browser.run("return typologueDiscoverSpeech.requests.at(-1) === arguments[0];", first_clip),
             "the first recorded summary plays")
    select(second)
    wait_for(lambda: browser.run("return typologueDiscoverSpeech.paused.includes(arguments[0]);", first_clip),
             "replacing the preview stops the first recording")
    click(speaker, name)
    wait_for(lambda: browser.run("return typologueDiscoverSpeech.requests.at(-1) === arguments[0];", second_clip),
             "the second preview has its own recording")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: not visible_summary_speaker(), "portrait Discover hides the preview")
        wait_for(lambda: browser.run("return typologueDiscoverSpeech.paused.includes(arguments[0]);", second_clip),
                 "collapsing the preview stops its recording")
        list_shows_length(first, narrow=True)
        click('[data-action="discover-filter"]', CATALOG["discover.all_sources"], button=False)
        wait_for(lambda: browser.run('return document.querySelector(".discover-filter-dialog").open')
                 if is_web else label_point(browser, CATALOG["discover.filter_sources"]), "portrait source chooser")
        time.sleep(.22)
        browser.screenshot(snapshot_dir / f"{frontend}-discover-filter-portrait.png")
        click('.discover-filter-dialog button[value="cancel"]', CATALOG["common.cancel"])
        if is_web:
            click(f'[data-action="lesson"][data-lesson="{first}"].discover-compact-action', CATALOG["review.open_article_overview"])
        else:
            entry = entries[first]
            browser.pointer(*wait_for(lambda: flutter_discover_result_point(browser, entry["title"], entry["sentenceCount"], compact=True),
                                      "portrait article card"))
        click('[data-action="overview-back"]', CATALOG["common.back"])
        wait_for(lambda: browser.run("return !!document.querySelector('#discover-query')") if is_web
                 else label_point(browser, CATALOG["discover.search_or_url"]), "back to the portrait results")
        browser.size(1320, 880)
        wait_for(visible_summary_speaker, "return to the same preview in widescreen")
    list_shows_length("miyazawa-the-cat-office")
    select("miyazawa-the-cat-office")
    wait_for(lambda: (browser.run("""
        return document.querySelector('[data-preview-id="miyazawa-the-cat-office"]')?.getAttribute('aria-pressed') === 'true'
              && !!document.querySelector('#discover-preview-pane .discover-excerpt');
        """)
                      if is_web else label_point(browser, CATALOG["portion.choose"], button=True)),
             "a work without a summary remains browsable")
    assert not visible_summary_speaker()
    select("miyazawa-the-cat-office")
    wait_for(lambda: (browser.run("return !document.querySelector('#discover-preview-pane');")
                      if is_web else not label_point(browser, CATALOG["portion.choose"], button=True)),
             "selecting the same card closes its preview")
    select(second)
    wait_for(visible_summary_speaker, "select an editorial summary again")
    click(speaker, name)
    wait_for(lambda: browser.run("return typologueDiscoverSpeech.requests.length === 3;"), "play the visible summary again")
    pauses = browser.run("return typologueDiscoverSpeech.paused.length;")
    click('[data-action="discover-filter"]', CATALOG["discover.all_sources"], button=False)
    source_label = CATALOG["discover.source.aozora"]
    if is_web:
        click('.discover-filter-dialog button[value="source:pack:aozora"]', source_label)
    else:
        point = wait_for(lambda: browser.run("""
            const option = [...document.querySelectorAll('flt-semantics[role="button"]')].find(node =>
                (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0]);
            const bounds = option?.getBoundingClientRect();
            return bounds?.width && bounds.height ? [Math.round(bounds.x + bounds.width / 2),
                                                     Math.round(bounds.y + bounds.height / 2)] : null;
        """, source_label), "the exact source choice in the Flutter dialog")
        browser.pointer(*point)
    wait_for(lambda: not visible_summary_speaker(), "source filter removes the earlier selection")
    wait_for(lambda: browser.run("return typologueDiscoverSpeech.paused.length > arguments[0];", pauses),
             "source filter stops the hidden summary")
    wait_for(lambda: card_point(first) and card_point("miyazawa-the-cat-office") and not card_point(second),
             "one Aozora source contains both editions")
    click('[data-action="discover-filter"]', source_label, button=False)
    choose_active = '.discover-filter-dialog button[aria-pressed="true"][value="source:pack:aozora"]'
    wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", choose_active)
             if is_web else label_point(browser, CATALOG["discover.filter_sources"]), "active source in the chooser")
    time.sleep(.22)
    browser.screenshot(snapshot_dir / f"{frontend}-discover-filter-wide.png")
    click('.discover-filter-dialog button[value="cancel"]', CATALOG["common.cancel"])

    click('#discover-query', CATALOG["discover.search_or_url"], button=False)
    browser.keys("9")
    wait_for(lambda: not card_point(first), "search applies inside the source")
    click('[data-action="discover-filter"]', source_label, button=False)
    click(choose_active, source_label)
    assert not card_point(first), "search remains applied after reopening the source filter"
    assert browser.engine("listPracticeSessions", {}) == before
    print(f"{frontend}: responsive Discover cards, source filtering, and scoped summary playback", flush=True)


def check_overview_entry(browser, frontend, snapshot_dir, widescreen_only, *, native=False):
    is_web = frontend == "web"
    lesson = "soseki-cat-opening"
    selection = {"trackId": "ja-zh-CN", "lessonId": lesson, "revision": 1}
    open_lesson = f'[data-action="lesson"][data-lesson="{lesson}"]'
    open_label = CATALOG["review.open_article_overview"]
    heading = CHINESE["overview"]
    back = '[data-action="overview-back"]'
    back_label = CATALOG["common.back"]

    def wait_for_flutter_layout():
        if native and not is_web:
            # Native WebKit can resize the window before Flutter lays out its controls.
            wait_for(lambda: browser.run("""
                const pane = document.querySelector('flt-glass-pane')?.getBoundingClientRect();
                return pane && Math.abs(pane.width - innerWidth) < 2 &&
                    Math.abs(pane.bottom - innerHeight) < 8;
            """), 'Flutter layout matches the resized window before locating controls')

    def visible(selector, label):
        if not is_web:
            return label_point(browser, label)
        return browser.run("""
            const bounds = document.querySelector(arguments[0])?.getBoundingClientRect();
            return bounds?.width ? [Math.round(bounds.x + bounds.width / 2),
                                    Math.round(bounds.y + bounds.height / 2)] : null;
        """, selector)

    def click(selector, label):
        wait_for(lambda: visible(selector, label), label)
        if is_web:
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def assert_heading():
        def at_top():
            if not is_web and not label_point(browser, heading):
                return False
            position = (visible("[data-action=overview-back]", heading) if is_web else
                        label_point(browser, CATALOG["common.back"], button=True))
            return position and 0 < position[1] < 90
        wait_for(at_top, "overview opens at its heading")

    def preview_checkpoint():
        return browser.engine("previewArticleOverview", selection)["checkpoint"]

    def keyboard_open(selector, label):
        tab_to(browser, is_web, selector, label, max_steps=36)
        browser.keys("\ue007")
        assert_heading()
        wait_for(lambda: has_keyboard_focus(browser, is_web, back, back_label), "overview Back receives focus")

    def keyboard_return(selector, label, *, library=False):
        tab_to(browser, is_web, back, back_label)
        browser.keys("\ue007")

        expected = f'{label}, {CHINESE["cat"]}' if library and not is_web else label
        wait_for(lambda: has_keyboard_focus(browser, is_web, selector, expected, exact=library),
                 "focus returns to the exact overview opener")

    initial_sessions = browser.engine("listPracticeSessions", {})
    initial_checkpoint = preview_checkpoint()
    assert initial_checkpoint.get("sessionId") is None
    keyboard_open(open_lesson, open_label)
    assert browser.engine("listPracticeSessions", {}) == initial_sessions
    time.sleep(.22)
    browser.screenshot(snapshot_dir / f"{frontend}-overview-wide.png")
    keyboard_return(open_lesson, open_label, library=True)
    wait_for(lambda: visible(open_lesson, open_label), "return to My Practice")

    if not widescreen_only:
        browser.size(430, 540)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait practice library")
        wait_for(lambda: visible(".library-header h1", CATALOG["practice.library_title"]), "practice heading")
        focus_x11_window(430, 540)
        wait_for_flutter_layout()
        if is_web:
            browser.run("window.scrollTo(0, 180)")
        else:
            browser.run("""
                const x = 210, y = 350;
                document.elementFromPoint(x, y).dispatchEvent(new WheelEvent('wheel', {
                    clientX: x, clientY: y, deltaY: 180, bubbles: true, composed: true, cancelable: true,
                }));
            """)
        offset = wait_for(lambda: (point if (point := visible(open_lesson, open_label)) and
                                  75 < point[1] < 260 else None), "scrolled origin with a visible lesson")
        keyboard_open(open_lesson, open_label)
        action = wait_for(lambda: compact_overview_start(browser, is_web), "full-width Start above portrait navigation")
        scroll_overview_to_end(browser, is_web)
        wait_for(lambda: compact_overview_text_visible(browser, is_web, 'A nameless cat introduces itself.', action),
                 "last translation can scroll above Start")
        assert compact_overview_start(browser, is_web) == action
        keyboard_return(open_lesson, open_label, library=True)
        wait_for(lambda: (point := visible(open_lesson, open_label)) and abs(point[1] - offset[1]) <= 2,
                 "portrait Post-Back position matches the originating row")
        browser.size(430, 920)
        wait_for(lambda: browser.run("return innerHeight >= 880"), "full portrait overview capture")
        focus_x11_window(430, 920)
        wait_for_flutter_layout()
        click(open_lesson, open_label)
        assert_heading()
        time.sleep(.22)
        browser.screenshot(snapshot_dir / f"{frontend}-overview-portrait.png")
    else:
        click(open_lesson, open_label)
    assert preview_checkpoint() == initial_checkpoint
    assert browser.engine("listPracticeSessions", {}) == initial_sessions

    click('[data-action="start"]', CHINESE["start"])
    wait_for(lambda: visible('[data-action="focus"]', CHINESE["focus"]), "practice starts")
    browser.keys("wa")
    typed = wait_for(lambda: saved if (saved := preview_checkpoint())["typed"] == "wa" else None,
                     "original input plan accepts partial romaji")
    assert len(browser.engine("listPracticeSessions", {})["sessions"]) == 1
    if not widescreen_only:
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "study returns to widescreen")
        focus_x11_window(1320, 880)
        wait_for_flutter_layout()
    click('[data-action="overview"]', CHINESE["overview_link"])
    assert_heading()
    if is_web:
        browser.run("window.dispatchEvent(new PageTransitionEvent('pagehide'));")
        wait_for(lambda: browser.engine("listPracticeSessions", {})["sessions"][0]["status"] == "paused",
                 "backgrounding from the overview pauses the active session")
    click('[data-action="overview-back"]', CATALOG["common.back"])
    wait_for(lambda: visible('[data-action="focus"]', CHINESE["focus"]), "return to the same Study view")
    if is_web:
        resumed = preview_checkpoint()
        assert_practice_position(typed, resumed, 2)
        typed = resumed
    else:
        resumed = preview_checkpoint()
        assert resumed == typed, (typed, resumed)

    if is_web:
        browser.run("""
            const bridge = window.__TAURI__;
            const core = bridge.core;
            let hold = true;
            window.__TAURI__ = {...bridge, core: {...core, invoke(command, args) {
                const result = core.invoke(command, args);
                if (!hold || args?.request?.operation !== 'listDiscoverDetails') return result;
                hold = false;
                return result.then(reply => new Promise(resolve => {
                    window.typologueReleaseDiscoverDetails = () => resolve(reply);
                }));
            }}};
        """)
    click('[data-action="nav-discover"]', CHINESE["discover"])
    paused = wait_for(lambda: results[0] if (results := browser.engine("listPracticeSessions", {})["sessions"])
                      and results[0]["status"] == "paused" else None, "leaving Study saves a pause")
    if is_web:
        wait_for(lambda: browser.run("return !!window.typologueReleaseDiscoverDetails;"), "Discover refresh is pending")
        click(f'[data-action="discover-preview"][data-preview-id="{lesson}"]',
              CATALOG["discover.preview_article"].format(title=CHINESE["cat"]))
    else:
        flutter_discover_result(browser, CHINESE["cat"], 2)
    wait_for(lambda: visible('[data-action="discover-speak-summary"]', CATALOG["a11y.read_summary"]),
             "the selected editorial preview has loaded")
    selected_preview = f'#discover-preview-pane {open_lesson}'
    keyboard_open(selected_preview, CHINESE["start"])
    if is_web:
        browser.run("""
            window.typologuePreviousOverviewBack = document.activeElement;
            window.typologueReleaseDiscoverDetails();
        """)
        wait_for(lambda: browser.run("return !window.typologuePreviousOverviewBack.isConnected;"), "Discover refresh redraws the overview")
        assert has_keyboard_focus(browser, is_web, back, back_label)
    assert browser.engine("listPracticeSessions", {})["sessions"] == [paused]
    keyboard_return(selected_preview, CHINESE["start"])
    wait_for(lambda: visible("#discover-query", CATALOG["discover.search_or_url"]), "return to the selected Discover preview")
    keyboard_open(selected_preview, CHINESE["start"])
    if not widescreen_only:
        browser.size(430, 920)
        wait_for(lambda: browser.run("return innerWidth < 768;"), "portrait while the overview is open")
        focus_x11_window(430, 920)
        wait_for_flutter_layout()
        compact_card = f'.discover-compact-action{open_lesson}'
        compact_label = CATALOG["discover.open_article_named"].format(title=CHINESE["cat"])
        keyboard_return(compact_card, compact_label)
        assert browser.engine("listPracticeSessions", {})["sessions"] == [paused]
        keyboard_open(compact_card, compact_label)
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768;"), "widescreen while the overview is open")
        focus_x11_window(1320, 880)
        wait_for_flutter_layout()
        wide_card = f'[data-action="discover-preview"][data-preview-kind="lesson"][data-preview-id="{lesson}"]'
        wide_label = CATALOG["discover.preview_article"].format(title=CHINESE["cat"])
        keyboard_return(wide_card, wide_label)
        assert browser.engine("listPracticeSessions", {})["sessions"] == [paused]
        keyboard_open(selected_preview, CHINESE["start"])
    click('[data-action="start"]', CHINESE["start"])
    wait_for(lambda: visible('[data-action="focus"]', CHINESE["focus"]), "continue the paused run")
    restored = preview_checkpoint()
    assert_practice_position(typed, restored, 2)
    sessions = browser.engine("listPracticeSessions", {})["sessions"]
    assert len(sessions) == 1
    session = sessions[0]

    browser.run("""
        const bridge = window.__TAURI__;
        const audit = window.typologueNavigationSave = {bridge, saves: []};
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            if (args?.request?.operation !== 'savePracticeProgress') return bridge.core.invoke(command, args);
            const request = args.request.payload;
            audit.saves.push({
                typed: request.checkpoint.typed, expectedVersion: request.expectedVersion,
                acceptedDelta: request.acceptedDelta, errorDelta: request.errorDelta,
                status: request.requestedStatus ?? null, completed: request.completed,
                sessionId: request.sessionId, planId: request.planId,
            });
            const first = audit.saves.length === 1;
            const result = await bridge.core.invoke(command, args);
            if (first) await new Promise(resolve => { audit.release = resolve; });
            return result;
        }}};
    """)
    try:
        browser.keys("g")
        wait_for(lambda: browser.run("return typeof typologueNavigationSave.release === 'function';"),
                 "first typing batch commits with its reply held")
        assert preview_checkpoint()["typed"] == "wag"
        browser.keys("a")
        if is_web:
            wait_for(lambda: browser.run("return document.querySelector('.hint-done')?.textContent === 'waga';"),
                     "the next key is projected while the first reply is held")
        click('[data-action="nav-settings"]', CHINESE["settings"])
        time.sleep(1.25)
        assert not visible("#appearance-select", CATALOG["settings.appearance.title"]), (
            "navigation waits beyond one second for the held typing reply"
        )
        assert preview_checkpoint()["typed"] == "wag"
        assert browser.run("return typologueNavigationSave.saves.length;") == 1
        browser.run("typologueNavigationSave.release();")
        wait_for(lambda: visible("#appearance-select", CATALOG["settings.appearance.title"]),
                 "Settings opens after typing and pause complete")
        saves = browser.run("return typologueNavigationSave.saves;")
        assert [(save["typed"], save["acceptedDelta"], save["status"]) for save in saves] == [
            ("wag", 1, None), ("waga", 1, None), ("waga", 0, "paused"),
        ], saves
        assert [save["expectedVersion"] for save in saves] == list(range(restored["sequence"], restored["sequence"] + 3))
        assert all(save["sessionId"] == session["id"] and save["planId"] == session["planId"]
                   and save["errorDelta"] == 0 and save["completed"] == [] for save in saves), saves
        saved = preview_checkpoint()
        assert_practice_position(restored | {"typed": "waga", "accepted": restored["accepted"] + 2}, saved, 3)
        paused = browser.engine("listPracticeSessions", {})["sessions"]
        assert len(paused) == 1 and paused[0]["id"] == session["id"] and paused[0]["status"] == "paused", paused
    finally:
        browser.run("""
            const audit = window.typologueNavigationSave;
            window.__TAURI__ = audit.bridge;
            audit.release?.();
            delete window.typologueNavigationSave;
        """)
    print(f"{frontend}: read-only overview, keyboard return across layouts, and ordered navigation saves", flush=True)


def check_dialogue_turns(browser, frontend, snapshots, widescreen_only, library):
    web = frontend == "web"
    lesson = next(item for item in library["lessons"] if item["id"] == "voa-level-1-lesson-1")
    selection = {"trackId": "en-zh-CN", "lessonId": lesson["id"], "revision": lesson["revision"]}
    source = f'[data-action="lesson"][data-lesson="{lesson["id"]}"]'
    layouts = [(1320, 880, "wide")]
    if not widescreen_only:
        layouts.append((430, 920, "portrait"))

    def found(selector, label):
        if web:
            return browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector)
        return label_point(browser, label, button=True)

    def click(selector, label):
        wait_for(lambda: found(selector, label), label)
        if web:
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def resize(width, height):
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "dialogue viewport")
        if os.environ.get("DISPLAY"):
            focus_x11_window(width, height)
        time.sleep(.3)

    def capture(view, layout):
        browser.pointer(4, 370)
        time.sleep(.22)
        browser.screenshot(snapshots / f"{frontend}-dialogue-{view}-{layout}.png")

    def scroll(amount):
        browser.run("""
            const x = innerWidth * .45, y = innerHeight * .55;
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, clientX: x, clientY: y, deltaY: arguments[0], cancelable: true,
            }));
        """, amount)

    def click_below(selector, label):
        if not web:
            footer_top = browser.run("return innerHeight - (innerWidth < 768 ? 70 : 0);")

            def visible():
                point = found(selector, label)
                if point and point[1] < footer_top:
                    return True
                scroll(180)
                time.sleep(.25)
                return False

            wait_for(visible, f"scroll to {label}")
        click(selector, label)

    def headings(scope, line_selector):
        return browser.run("""
            return [...document.querySelectorAll(arguments[0] + ' ' + arguments[1])].slice(0, 3)
                .map(row => row.querySelector('.dialogue-speaker')?.textContent ?? null);
        """, scope, line_selector)

    def passed_first_turn(scope, line_selector):
        if web:
            return headings(scope, line_selector) == ["Pete", None, "Anna"]
        return browser.run("""
            const labels = [...document.querySelectorAll('flt-semantics')].map(node => ({
                name: (node.getAttribute('aria-label') || node.textContent).trim(),
                rect: node.getBoundingClientRect(),
            })).filter(({rect}) => rect.width > 0 && rect.height > 0 && rect.top >= 0 &&
                rect.bottom <= innerHeight).sort((a, b) => a.rect.top - b.rect.top);
            const start = labels.find(item => item.name === 'Pete');
            const question = labels.find(item => item.name === 'Are you Anna?' || item.name === 'Are');
            const answer = labels.find(item => item.name === 'Anna' && item.rect.top > question?.rect.top);
            return !!(start && question && answer && start.rect.top < question.rect.top);
        """)

    def verify_lines_fit():
        if web:
            overflow = browser.run("""
                const width = document.querySelector('[data-typing-lines]').clientWidth;
                return [...document.querySelectorAll('[data-typing-lines] .line')]
                    .filter(line => line.scrollWidth > width + 1)
                    .map(line => [line.textContent, line.scrollWidth, width]);
            """)
            assert not overflow, overflow[:1]
            hint = browser.run("""
                const hint = document.querySelector('[data-typing-lines] .unit.active .hint');
                return [hint?.textContent, hint?.getBoundingClientRect().height];
            """)
            assert hint[0] == "hi" and hint[1] < 24, hint

    click('[data-action="nav-practice"]', CHINESE["practice"])
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"])
        flutter_click(browser, CHINESE["english"])
    click(source, lesson["title"])
    mode = '[data-action="focus"]'
    start = '[data-action="start"]'
    def overview():
        if web:
            return browser.run("return !!document.querySelector('.overview-title');")
        return label_point(browser, CHINESE["overview"])

    wait_for(lambda: found(mode, CHINESE["focus"]) or found(start, CHINESE["start"]) or overview(),
             "dialogue Study or overview")
    if not found(mode, CHINESE["focus"]):
        def start_visible():
            if found(start, CHINESE["start"]):
                return True
            scroll_overview_to_end(browser, web)
            return False

        wait_for(start_visible, "dialogue Start is visible")
        click(start, CHINESE["start"])
    wait_for(lambda: found(mode, CHINESE["focus"]), "dialogue Study is open")
    data = browser.engine("open", selection)
    sentences = data["lesson"]["sentences"]
    assert [(line["speaker"], line["text"]) for line in sentences[:3]] == [
        ("Pete", "Hi!"), ("Pete", "Are you Anna?"), ("Anna", "Yes!"),
    ]
    progress = data["checkpoint"]
    assert progress["sentence"] == 0 and progress["unit"] == 0
    typing = data.get("inputKeys") or [[unit["keys"] for unit in line["units"]] for line in sentences]

    for width, height, layout in layouts:
        resize(width, height)
        wait_for(lambda: passed_first_turn("[data-typing-lines]", ".line"), "speaker change in Standard Study")
        verify_lines_fit()
        capture("study", layout)
        click(mode, CHINESE["focus"])
        wait_for(lambda: found('.shell.focus ' + mode, CHINESE["exit"]) and passed_first_turn("[data-typing-lines]", ".line"),
                 "speaker change in the Focus sheet")
        verify_lines_fit()
        capture("focus", layout)
        click(mode, CHINESE["exit"])
    assert_practice_position(progress, browser.engine("open", selection)["checkpoint"], 0)

    def type_line(index):
        keys = "".join(choices[0] for choices in typing[index] if choices)
        browser.keys(keys)
        return wait_for(lambda: state if (state := browser.engine("open", selection)["checkpoint"])["complete"] or state["sentence"] > index else None,
                        f"typed dialogue sentence {index + 1}")

    def enable_typing():
        resize(430, 920)
        click_below('[data-action="type"]', CATALOG["draft.type"])

    enable_typing()
    type_line(0)
    after_turn = type_line(1)
    assert after_turn["sentence"] == 2 and after_turn["errors"] == 0
    context = browser.engine("getPassageContext", {"selection": selection, "sentence": 2, "units": [0, 1]})
    assert [row["speaker"] for row in context[:3]] == ["Pete", "Pete", "Anna"]
    assert context[2]["highlighted"] and "".join(context[2]["span"]) == "Yes!"

    def speaker_by_sentence(scope):
        if web:
            return browser.run("""return document.querySelector(arguments[0] + ' .dialogue-speaker')?.textContent === 'Anna';""", scope)
        if scope == '.study-sentence':
            locate = found('', CATALOG["practice.locate_source_sentence"])
            if not locate:
                return False
            return browser.run("""
                const [x, y] = arguments[0];
                const labels = [...document.querySelectorAll('flt-semantics')].filter(node => {
                    const rect = node.getBoundingClientRect();
                    return rect.width > 0 && rect.height > 0 && rect.top >= 0 && rect.bottom < y &&
                        Math.abs(rect.left - x) < 150;
                });
                const named = text => labels.filter(node =>
                    (node.getAttribute('aria-label') || node.textContent).trim() === text);
                return named('Anna').some(name => named('Yes!').some(line => {
                    const a = name.getBoundingClientRect(), b = line.getBoundingClientRect();
                    return Math.abs(a.left - b.left) < 4 && b.top >= a.bottom && b.top - a.bottom < 50;
                }));
            """, locate)
        speaker = label_point(browser, "Anna")
        utterance = label_point(browser, "Yes!")
        return speaker and utterance and speaker[1] < utterance[1]

    for width, height, layout in layouts:
        resize(width, height)
        if layout == "portrait":
            click_below('[data-action="tab-sentence"]', CATALOG["practice.sentence_tab"])
        elif web and not found('.study-sentence', CATALOG["practice.current_sentence"]):
            click('[data-action="study-sentence"]', CATALOG["practice.current_sentence"])
        elif not web:
            scroll(-10_000)
            time.sleep(.35)
            if not found('', CATALOG["practice.locate_source_sentence"]):
                click_below('[data-action="study-sentence"]', CATALOG["practice.current_sentence"])
                scroll(-10_000)
                time.sleep(.35)
        if not web and layout == "portrait":
            scroll(200)
            time.sleep(.35)
        wait_for(lambda: speaker_by_sentence('.study-sentence'), "speaker in the current-sentence inspector")
        click('.study-sentence [data-action="review-occurrence"]', CATALOG["practice.locate_source_sentence"])
        wait_for(lambda: browser.run("""const active = document.querySelector('.review-active-sentence');
            return active?.previousElementSibling?.textContent === 'Anna' && active.querySelector('p').textContent.trim() === 'Yes!';""")
            if web else label_point(browser, CATALOG["review.article_source_sentence"]) and speaker_by_sentence('.review-context'),
            "speaker next to the exact highlighted utterance")
        capture("source", layout)
        click('[data-action="review-occurrence-back"]', CATALOG["common.back"])

    assert_practice_position(after_turn, browser.engine("open", selection)["checkpoint"], 0)
    enable_typing()
    for index in range(2, len(sentences)):
        typed = type_line(index)
    assert typed["complete"] and typed["errors"] == 0

    for width, height, layout in layouts:
        resize(width, height)
        if web:
            browser.run("window.scrollTo(0, 0);")
        else:
            scroll(-10_000)
            time.sleep(.25)
        wait_for(lambda: passed_first_turn(".review-reading", "p"), "speaker change in completed passage review")
        capture("review", layout)
    assert_practice_position(typed, browser.engine("open", selection)["checkpoint"], 0)
    print(f"{frontend}: published speaker turns in Study, Focus, original sentence and completed review", flush=True)


def check_course_next_lesson(browser, frontend, snapshots, widescreen_only, library):
    web = frontend == "web"
    lessons = {item["id"]: item for item in library["lessons"]}
    revision = library["packRevision"]
    course = [lessons[f"voa-level-1-lesson-{number}"]
              for number, minimum in ((1, 18), (2, 18), (3, 29), (4, 30), (5, 33), (6, 35))
              if revision >= minimum]
    first, second, *later_lessons = course
    for previous, following in zip(course, course[1:]):
        assert previous.get("nextLessonId") == following["id"], "use a pack with the VOA lesson sequence"

    def address(lesson):
        return {"trackId": "en-zh-CN", "lessonId": lesson["id"], "revision": lesson["revision"]}

    source, successor = address(first), address(second)

    def complete_lesson(selection, session_id=None):
        checkpoint = browser.remote("POST", "/execute/async", {"script": """
            const [selection, sessionId, done] = arguments;
            const invoke = (operation, payload) => window.__TAURI__.core.invoke('engine', {request: {operation, payload}});
            (async () => {
                const study = sessionId ? await invoke('resumePractice', {sessionId}) :
                    await invoke('beginPractice', {selection, sessionId: 'course-first', inputProfile: {}});
                const keys = study.inputKeys ?? study.lesson.sentences.map(sentence => sentence.units.map(unit => unit.keys));
                const maximum = keys.flat().reduce((sum, alternatives) => sum + (alternatives[0]?.length ?? 0), 0);
                let {checkpoint} = study;
                for (let count = 0; !checkpoint.complete && count < maximum; count++) {
                    const {sentence, unit, typed, sequence} = checkpoint;
                    const key = keys[sentence][unit][0]?.[typed.length];
                    if (!key) throw Error('course checkpoint needs a valid key');
                    const result = await invoke('input', {selection, sequence, key, elapsedMs: 250});
                    if (result.rejected || result.checkpoint.sequence <= sequence) throw Error('course key did not advance');
                    checkpoint = result.checkpoint;
                }
                return checkpoint;
            })().then(done, error => done({error: String(error.message ?? error)}));
        """, "args": [selection, session_id]})
        assert checkpoint.get("complete"), checkpoint
        return checkpoint

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def has_title(selector, title):
        return browser.run("""
            const [web, selector, title] = arguments;
            const nodes = document.querySelectorAll(web ? selector : 'flt-semantics');
            return [...nodes].some(node => (node.getAttribute('aria-label') || node.textContent).trim() === title &&
                node.getClientRects().length);
        """, web, selector, title)

    def wait_for_library():
        wait_for(lambda: has_title('.library-header h1', CATALOG["practice.library_title"]), "return to the practice library")

    def open_library(from_study=False):
        if from_study and not web:
            flutter_click(browser, CATALOG["draft.back_to_library"], button=True)
        else:
            click('[data-action="nav-practice"]', CHINESE["practice"])
        wait_for_library()

    def open_review(lesson):
        wait_for_library()
        row = f'[data-action="lesson"][data-lesson="{lesson["id"]}"]'
        click(row, f'{CATALOG["review.open"]}, {lesson["title"]}')
        wait_for(lambda: has_title('.review-identity h2', lesson["title"]), f'completed review for {lesson["title"]}')

    def sessions():
        return browser.engine("listPracticeSessions", {})["sessions"]

    open_library()
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"])
        flutter_click(browser, CHINESE["english"])
    if later_lessons:
        before = sessions()
        browser.size(1320, 880)
        click('[data-action="nav-discover"]', CHINESE["discover"])
        source_name = library["sources"]["voa-lesson-1"]["name"]
        click('[data-action="discover-filter"]', CATALOG["discover.all_sources"])
        click('.discover-filter-dialog button[value="source:voa-lesson-1"]', source_name)
        titles = [lesson["title"] for lesson in [*course, lessons["voa-welcome"]]]
        preview = CATALOG["discover.preview_article"]
        wait_for(lambda: browser.run("""
            const [web, titles, labels, prefix] = arguments;
            if (web && document.querySelector('.discover-filter-dialog[open]')) return false;
            const nodes = web ? [...document.querySelectorAll('.discover-card')] :
                [...document.querySelectorAll('flt-semantics[role="button"]')].filter(node =>
                    (node.getAttribute('aria-label') || node.textContent).includes(prefix));
            return nodes.length === titles.length && nodes.every((node, index) => {
                if (web) return node.querySelector('h2')?.textContent === titles[index] &&
                    node.querySelector('.discover-level')?.textContent === 'Beginner';
                const label = node.getAttribute('aria-label') || node.textContent;
                return label.includes(labels[index]) && label.includes('Beginner');
            });
        """, web, titles, [preview.format(title=title) for title in titles], preview.split("{title}")[0]),
                 "the beginner dialogues in order followed by the original excerpt in the VOA source")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-voa-course-discover-wide.png")
        assert sessions() == before
    seeded = complete_lesson(source)
    open_library()
    next_button = '[data-action="review-next-lesson"]'
    next_label = CATALOG["review.next_lesson_named"].format(title=second["title"])
    elements_button = '[data-action="personal-elements"]'
    elements_label = CATALOG["review.language_elements"]
    elements_back = '[data-personal="back"]'
    back = '[data-action="overview-back"]'
    back_label = CATALOG["common.back"]
    browser.run("""
        const lesson = arguments[0];
        const bridge = window.__TAURI__;
        const core = bridge.core;
        const probe = window.typologueCourseProbe = {requests: 0, hold: true};
        window.__TAURI__ = {...bridge, core: {...core, invoke(command, args) {
            const response = core.invoke(command, args);
            const request = args?.request;
            if (request?.operation !== 'previewArticleOverview' || request.payload.lessonId !== lesson) return response;
            probe.requests++;
            if (!probe.hold) return response;
            return response.then(result => new Promise(resolve => {
                probe.release = () => {
                    delete probe.release;
                    resolve(result);
                };
            }));
        }}};
    """, second["id"])

    def overview_open(title):
        if web:
            return browser.run("return !!document.querySelector(arguments[0]) && document.querySelector('.overview-title h2')?.textContent === arguments[1];", back, title)
        return label_point(browser, CHINESE["overview"]) and label_point(browser, title)

    def check_review_actions(layout):
        controls = [
            ('.review-identity h2', first["title"]),
            (next_button, next_label),
            (elements_button, elements_label),
            ('.completion-metrics p:first-child span', CATALOG["review.metric.study_time"]),
            ('.completion-metrics p:nth-child(4) span', CATALOG["common.units.characters"]),
        ]
        bounds = wait_for(lambda: browser.run("""
            const [web, controls] = arguments;
            const semantics = web ? [] : [...document.querySelectorAll('flt-semantics')];
            const bounds = controls.map(([selector, name]) => {
                const node = web ? document.querySelector(selector) : semantics.find(node =>
                    !node.querySelector('flt-semantics') &&
                    (node.getAttribute('aria-label') || node.textContent).trim() === name &&
                    node.getBoundingClientRect().width > 0);
                return node?.getBoundingClientRect();
            });
            return bounds.every(rect => rect?.width > 0) ? bounds.map(rect =>
                ({top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right})) : null;
        """, web, controls), "review heading and metric positions")
        title, next_action, elements_action, duration_metric, character_metric = bounds
        assert title["bottom"] <= next_action["top"], bounds
        assert max(next_action["bottom"], elements_action["bottom"]) <= duration_metric["top"], bounds
        assert next_action["right"] < elements_action["left"], bounds
        if layout == "portrait":
            assert abs(next_action["top"] - elements_action["top"]) <= 3, bounds
            assert duration_metric["bottom"] < character_metric["top"], bounds
        else:
            assert abs(elements_action["top"] - title["top"]) <= 10, bounds
            assert abs(duration_metric["top"] - character_metric["top"]) <= 3, bounds
        browser.pointer(2, 2)
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-course-review-{layout}.png")

        tab_to(browser, web, elements_button, elements_label)
        top = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, elements_back, back_label), "focus Back in Language Elements")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, elements_button, elements_label), "Language Elements regains keyboard focus")
        assert abs(focused_top(browser) - top) <= 3

    def open_next(scroll_while_waiting=False):
        tab_to(browser, web, next_button, next_label, reverse=True)
        position = focused_top(browser)
        if scroll_while_waiting:
            browser.run("typologueCourseProbe.hold = true;")
        browser.keys("\ue007")
        if scroll_while_waiting:
            wait_for(lambda: browser.run("return !!typologueCourseProbe.release;"), "successor waits while reading the review")
            browser.run("""
                if (arguments[0]) window.scrollBy(0, 60);
                else {
                    const x = Math.round(innerWidth * .7), y = Math.round(innerHeight * .7);
                    document.elementFromPoint(x, y).dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 60, bubbles: true, composed: true, cancelable: true,
                    }));
                }
            """, web)
            position = wait_for(lambda: point if (point := focused_top(browser)) > 20 and abs(point - position) > 8 else None,
                                "review moves while the successor is loading")
            browser.run("typologueCourseProbe.hold = false; typologueCourseProbe.release();")
        wait_for(lambda: overview_open(second["title"]), "the successor's own overview")
        return position

    layouts = [(1320, 880, "wide")]
    if not widescreen_only:
        layouts.append((430, 740, "portrait"))
    partial = ""
    session_id = None
    for width, height, layout in layouts:
        browser.size(width, height)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", width < 768), "course layout")
        focus_x11_window(width, height)
        open_review(first)
        before = sessions()
        check_review_actions(layout)
        if layout == "wide":
            tab_to(browser, web, next_button, next_label, reverse=True)
            browser.keys("\ue007")
            wait_for(lambda: browser.run("return !!typologueCourseProbe.release;"), "held successor preview")
            browser.keys("\ue007")
            assert browser.run("return typologueCourseProbe.requests;") == 1
            for tab, key in [("word", "practice.word_tab"), ("article", "review.article_tab")]:
                click(f'[data-action="review-tab"][data-tab="{tab}"]', CATALOG[key])
            browser.remote("POST", "/execute/async", {"script": """
                const done = arguments[0];
                typologueCourseProbe.hold = false;
                typologueCourseProbe.release();
                requestAnimationFrame(() => requestAnimationFrame(() => done(true)));
            """, "args": []})
            assert not overview_open(second["title"]), "a superseded preview opened after changing review tabs"
            assert sessions() == before
        top = open_next(scroll_while_waiting=layout == "wide")
        assert sessions() == before
        if layout == "portrait":
            wait_for(lambda: compact_overview_start(browser, web), "successor Start above bottom navigation")
        browser.screenshot(snapshots / f"{frontend}-course-next-{layout}.png")
        tab_to(browser, web, back, back_label)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, next_button, next_label), "Next lesson regains keyboard focus")
        assert abs(focused_top(browser) - top) <= 3
        open_next()
        if layout == "wide":
            scroll_overview_to_end(browser, web)
        click('[data-action="start"]', CHINESE["start"])
        wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');") if web else
                 label_point(browser, CHINESE["focus"]), "Start opens the successor practice")
        checkpoint = browser.engine("open", successor)["checkpoint"]
        assert checkpoint["typed"] == partial
        assert session_id is None or session_id == checkpoint["sessionId"], checkpoint
        session_id = checkpoint["sessionId"]
        key = "h" if layout == "wide" else "e"
        browser.keys(key)
        partial += key
        wait_for(lambda: browser.engine("open", successor)["checkpoint"]["typed"] == partial, "successor accepts its next key")
        assert browser.engine("open", source)["checkpoint"] == seeded
        assert len(sessions()) == 2
        open_library(from_study=True)

    completed = [(source, seeded)]

    def check_completed():
        for selection, checkpoint in completed:
            assert browser.engine("open", selection)["checkpoint"] == checkpoint

    for number, (previous, following) in enumerate(zip(course[1:], later_lessons), 3):
        row = f'[data-action="lesson"][data-lesson="{previous["id"]}"]'
        wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", row) if web else
                 label_point(browser, previous["title"], button=True), f"return to the practice library before finishing Lesson {number - 1}")
        previous_address = address(previous)
        completed.append((previous_address, complete_lesson(previous_address, session_id)))
        open_library()
        following_title = following["title"]
        following_label = CATALOG["review.next_lesson_named"].format(title=following_title)
        for width, height, layout in layouts:
            browser.size(width, height)
            wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", width < 768), "course layout")
            focus_x11_window(width, height)
            open_review(previous)
            before = sessions()
            tab_to(browser, web, next_button, following_label, reverse=True)
            browser.keys("\ue007")
            wait_for(lambda: overview_open(following_title), f"Lesson {number - 1} opens the Lesson {number} overview")
            if layout == "portrait":
                wait_for(lambda: compact_overview_start(browser, web), f"Lesson {number} Start above bottom navigation")
            browser.screenshot(snapshots / f"{frontend}-course-next-lesson-{number}-{layout}.png")
            assert sessions() == before
            tab_to(browser, web, back, back_label)
            browser.keys("\ue007")
            wait_for(lambda: has_keyboard_focus(browser, web, next_button, following_label), f"Lesson {number} action regains focus")
            check_completed()
            if layout != layouts[-1][2]:
                open_library()
        browser.keys("\ue007")
        wait_for(lambda: overview_open(following_title), f"reopen Lesson {number} from its course action")
        if widescreen_only:
            scroll_overview_to_end(browser, web)
        click('[data-action="start"]', CHINESE["start"])
        wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');") if web else
                 label_point(browser, CHINESE["focus"]), f"Start opens Lesson {number} practice")
        selected = address(following)
        opened = browser.engine("open", selected)
        checkpoint = opened["checkpoint"]
        assert checkpoint["sessionId"] != session_id and checkpoint["accepted"] == 0, checkpoint
        session_id = checkpoint["sessionId"]
        unit = opened["lesson"]["sentences"][checkpoint["sentence"]]["units"][checkpoint["unit"]]
        browser.keys(unit["keys"][0][0])
        wait_for(lambda: browser.engine("open", selected)["checkpoint"]["accepted"] == 1, f"Lesson {number} accepts the first key")
        check_completed()
        assert len(sessions()) == number
        if number < len(course):
            open_library(from_study=True)
    print(f"{frontend}: responsive review actions, keyboard Back, and the successor's own session", flush=True)


def check_study_panels(browser, frontend, snapshots, widescreen_only):
    web = frontend == 'web'
    selection = {'trackId': 'ja-zh-CN', 'lessonId': 'soseki-cat-opening', 'revision': 1}
    locate_label = CATALOG['practice.locate_source_sentence']
    sentence_locate = '.study-sentence [data-action="review-occurrence"]'
    current_label = CATALOG['practice.current_sentence']

    def point(selector, label):
        if not web:
            return label_point(browser, label, button=True)
        return browser.run("""
            const rect = document.querySelector(arguments[0])?.getBoundingClientRect();
            return rect?.width && rect.top >= 0 && rect.bottom <= innerHeight
                ? [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)] : null;
        """, selector)

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def state():
        return browser.engine('open', selection)

    def word_components(*rows):
        if not web:
            return (label_point(browser, CATALOG['practice.kanji_components'])
                    and label_point(browser, 'KanjiVG r20250816')
                    and all(label_point(browser, row) for row in rows))
        return browser.run("""
            const section = document.querySelector('.words .kanji-components');
            if (!section || section.querySelector('small').textContent !== 'KanjiVG r20250816') return false;
            const rect = section.getBoundingClientRect();
            if (rect.top < 0 || rect.bottom > innerHeight) return false;
            const rows = Array.from(section.querySelectorAll('li'), row => row.textContent);
            return JSON.stringify(rows) === JSON.stringify(arguments[0]);
        """, rows)

    def panel_shows(line, reference='zh-CN'):
        text, target = line['text'], line['translations'][reference]
        if not web:
            return label_point(browser, current_label) and label_point(browser, text) and label_point(browser, target)
        return browser.run("""
            const panel = document.querySelector('.study-sentence');
            const source = panel?.querySelector('.study-sentence-text');
            const shown = selector => [...source.querySelectorAll(selector)]
                .filter(node => getComputedStyle(node).visibility === 'visible');
            return source && shown('.reading-base, .sentence-reading-plain')
                .map(node => node.textContent).join('') === arguments[0]
                && shown('.reading-kana').some(node => node.textContent === arguments[2])
                && shown('.reading-romaji').some(node => node.textContent === 'ha (wa)')
                && !source.querySelector('button, .reading-keyline')
                && panel.querySelector('.translation p')?.textContent === arguments[1]
                && document.querySelectorAll('.study-grid .translation').length === 1;
        """, text, target, line['units'][0]['reading'])

    def check_translation_controls(line, partial, layout):
        toggle = '[data-action="translation"]'
        label = CATALOG['draft.translation']
        tab_to(browser, web, toggle, label, exact=True, max_steps=45)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, toggle, label, exact=True) and not panel_shows(line),
                 'translation collapses and keeps focus on its control')
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, toggle, label, exact=True) and panel_shows(line),
                 'translation reopens at the same control')
        reference = '#sentence-reference'
        chooser = CATALOG['settings.reference.choose']

        def chooser_open():
            if web:
                return browser.run("return !!document.querySelector('.choice-picker[open]');")
            return label_point(browser, chooser)

        tab_to(browser, web, reference, CATALOG['language.name.zh'], max_steps=45)
        for value, option in (('en', 'en'), ('zh-CN', 'zh')):
            option_label = CATALOG[f'language.name.{option}']
            browser.keys('\ue007')
            wait_for(chooser_open, 'reference chooser opens')
            browser.keys('\ue004x')
            tab_to(browser, web, f'.choice-picker [data-choice-option="{value}"]', option_label,
                   exact=True, max_steps=12)
            browser.keys('\ue007')
            wait_for(lambda: not chooser_open() and has_keyboard_focus(browser, web, reference, option_label)
                     and panel_shows(line, value),
                     'reference change preserves the selector and shows the selected translation')
        browser.keys('\ue007')
        wait_for(chooser_open, 'reopen the reference chooser')
        time.sleep(.2)
        browser.screenshot(snapshots / f'{frontend}-study-reference-picker-{layout}.png')
        browser.keys('\ue00c')
        wait_for(lambda: not chooser_open() and has_keyboard_focus(browser, web, reference, CATALOG['language.name.zh'])
                 and panel_shows(line),
                 'Escape retains the reference and restores focus to its selector')
        assert_practice_position(partial, state()['checkpoint'], 0)

    def check_word_detail(partial, layout):
        opener = '[data-action="review-current-word"]'
        label = CATALOG['practice.view_word']
        back = '[data-action="review-word-back"]'
        back_label = CATALOG['common.back']
        kanji = CATALOG['practice.kanji_reference']

        def shows_kanji_reference():
            if web:
                return browser.run("return !!document.querySelector('.words [data-kanji-reference]');")
            return label_point(browser, kanji)

        has_kanji_reference = 'kanjidic2' in browser.engine('library')['sources']
        if has_kanji_reference:
            wait_for(shows_kanji_reference, 'loaded character reference above View Word')
        tab_to(browser, web, opener, label, reverse=True, max_steps=48)
        offset = focused_top(browser)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, back, back_label), 'focus Back in Study Word Detail')
        if web:
            wait_for(lambda: browser.run("""
                return document.querySelector('.review-occurrence-text mark')?.textContent === arguments[0];
            """, '\u732b'), 'Study Word Detail marks the current word')
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, opener, label)
                 and (not has_kanji_reference or shows_kanji_reference())
                 and abs(focused_top(browser) - offset) <= 2, 'return to the Study word control and scroll')
        assert_practice_position(partial, state()['checkpoint'], 0)
        browser.screenshot(snapshots / f'{frontend}-study-word-panel-{layout}.png')

    click('[data-lesson="soseki-cat-opening"]', CHINESE['cat'])
    click('[data-action="start"]', CHINESE['start'])
    wait_for(lambda: point('[data-action="focus"]', CHINESE['focus']), 'active Standard Study')
    wait_for(lambda: word_components('\u543e = \u4e94 + \u53e3', '\u8f29 = \u975e + \u8eca'),
             'both kanji of the opening word')
    browser.keys('wagahai')
    wait_for(lambda: saved if (saved := state()['checkpoint'])['unit'] == 1 else None,
             'current word advances to the kana particle')
    wait_for(lambda: not (browser.run("return !!document.querySelector('.words .kanji-components');")
                          if web else label_point(browser, CATALOG['practice.kanji_components'])),
             'kana-only word has no kanji components')
    browser.keys('han')
    partial = wait_for(lambda: saved if (saved := state()['checkpoint'])['typed'] == 'n' else None,
                       'partial cat reading')
    first, second = state()['lesson']['sentences']
    assert first['units'][partial['unit']]['text'] == '\u732b'
    cat_components = '\u732b = \u2ea8 + \u82d7'
    wait_for(lambda: word_components(cat_components), 'kanji component for the current cat word')
    check_word_detail(partial, 'wide')

    tab_to(browser, web, '[data-action="study-sentence"]', current_label, reverse=web, max_steps=48)
    browser.keys('\ue007')
    wait_for(lambda: panel_shows(first) and (web or not label_point(browser, CATALOG['practice.kanji_components'])),
             'current sentence in the wide inspector')
    wide_position = wait_for(lambda: point(sentence_locate, locate_label), 'wide sentence action')
    assert wide_position[0] > 0.65 * 1320, wide_position
    browser.screenshot(snapshots / f'{frontend}-current-sentence-wide.png')
    check_translation_controls(first, partial, 'wide')

    if not widescreen_only:
        browser.size(430, 920)
        wait_for(lambda: browser.run('return innerWidth < 768'), 'portrait study')
        if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
            focus_x11_window(430, 920)
            wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in the resized Tauri window')
        wait_for(lambda: panel_shows(first), 'selection retained at portrait width')
        if web:
            assert browser.run("""
                const [overview, passage, tabs, panel] = ['.study-overview-compact', '.study-grid .passage',
                    '.study-tabs', '.study-sentence'].map(selector => document.querySelector(selector).getBoundingClientRect());
                return overview.bottom < passage.top && passage.bottom < tabs.top && tabs.bottom < panel.top;
            """)
        click('[data-action="overview-compact"]', CHINESE['overview_link'])
        wait_for(lambda: point('[data-action="overview-back"]', CATALOG['common.back']), 'compact overview action')
        click('[data-action="overview-back"]', CATALOG['common.back'])
        wait_for(lambda: panel_shows(first), 'summary back restores the sentence tab')
        click('[data-action="tab-word"]', CATALOG['practice.word_tab'])
        wait_for(lambda: point('.inspection .words h2', '\u732b') if web else label_point(browser, '\u732b'),
                 'word directly below the study tabs')
        browser.run("""
            if (arguments[0]) window.scrollBy(0, 280);
            else document.elementFromPoint(12, 600)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, clientX: 12, clientY: 600, deltaY: 280,
            }));
        """, web)
        wait_for(lambda: word_components(cat_components), 'same kanji components at portrait width')
        browser.pointer(4, 370)
        check_word_detail(partial, 'portrait')
        browser.run("""
            if (arguments[0]) window.scrollTo(0, 0);
            else document.elementFromPoint(12, 400)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, clientX: 12, clientY: 400, deltaY: -600,
            }));
        """, web)
        wait_for(lambda: point('[data-action="focus"]', CHINESE['focus']), 'restored top of portrait study')
        click('[data-action="tab-grammar"]', CATALOG['practice.grammar_tab'])
        wait_for(lambda: point('.inspection .grammar [data-action="review-occurrence"]', locate_label),
                 'ready grammar directly below the study tabs')
        browser.pointer(4, 117)
        browser.screenshot(snapshots / f'{frontend}-study-grammar-panel-portrait.png')
        click('[data-action="tab-sentence"]', CATALOG['practice.sentence_tab'])
        wait_for(lambda: panel_shows(first), 'active sentence and selected translation')
        browser.screenshot(snapshots / f'{frontend}-current-sentence-portrait.png')
        check_translation_controls(first, partial, 'portrait')
        before_scroll = wait_for(lambda: point(sentence_locate, locate_label), 'unscrolled sentence source action')
        browser.run("""
            if (arguments[0]) window.scrollBy(0, 72);
            else document.elementFromPoint(150, 450)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, clientX: 150, clientY: 450, deltaY: 72,
            }));
        """, web)
        wait_for(lambda: (position := point(sentence_locate, locate_label)) and position[1] + 25 < before_scroll[1],
                 'scrolled sentence panel before locating the source')

    source = CATALOG['review.article_source_sentence']
    tab_to(browser, web, sentence_locate, locate_label)
    origin = wait_for(lambda: point(sentence_locate, locate_label), 'keyboard activates the visible source control')
    browser.keys('\ue007')
    wait_for(lambda: browser.run("return document.querySelector('.review-active-sentence strong')?.textContent === arguments[0];",
                                 first['text']) if web else label_point(browser, source), 'entire sentence located in original passage')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', first['text']),
             'keyboard focus on the original sentence')
    check_original_sentence_layout(browser, web, with_speaker=True)
    layout = 'wide' if widescreen_only else 'portrait'
    browser.screenshot(snapshots / f'{frontend}-source-keyboard-{layout}.png')
    overview, overview_label = '[data-action="review-open-overview"]', CATALOG['review.open_article_overview']
    back = CATALOG['common.back']
    tab_to(browser, web, overview, overview_label)
    browser.keys('\ue007')
    wait_for(lambda: point('[data-action="overview-back"]', back), 'overview opened from the source')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="overview-back"]', back), 'keyboard focus on overview Back')
    browser.keys('\ue007')
    wait_for(lambda: point(overview, overview_label), 'overview Back restores the source page')
    wait_for(lambda: has_keyboard_focus(browser, web, overview, overview_label), 'focus restored to the source overview action')
    tab_to(browser, web, '[data-action="review-occurrence-back"]', back, reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, sentence_locate, locate_label), 'focus restored to the original source action')
    returned = wait_for(lambda: point(sentence_locate, locate_label), 'keyboard opener after Back')
    assert abs(origin[1] - returned[1]) <= 2, (origin, returned)
    assert_practice_position(partial, state()['checkpoint'], 0)
    browser.keys('ekodearu')
    wait_for(lambda: state()['checkpoint']['sentence'] == 1, 'typing continues from the same prefix')
    wait_for(lambda: panel_shows(second), 'panel follows the next source sentence and translation')
    print(f'{frontend}: sentence panels, translation and reference focus, kanji components, source and word round trips, preserved typing', flush=True)

    title = 'I Am a Cat'
    imported = browser.engine('importArticle', {
        'requestId': 'study-translation-retry', 'language': 'ja', 'title': title,
        'source': {'kind': 'text', 'text': first['text'] + second['text']},
    })
    address = {**imported['selection'], 'trackId': 'ja-zh-CN'}
    translated = first['translations']['zh-CN']
    retry_label = CATALOG['practice.translation_retry']
    retry_button = '[data-action="retry-study-translation"]'
    status_focus = '[data-study-focus="study-translation-result"]'
    pending_label = CATALOG['portion.translation_pending']
    toggle = '[data-action="translation"]'
    toggle_label = CATALOG['draft.translation']

    def focused_translation(label):
        if not web:
            return has_keyboard_focus(browser, web, status_focus, label)
        return browser.run("""
            const node = document.activeElement;
            return node?.matches(arguments[0]) && node.textContent.includes(arguments[1]) &&
                getComputedStyle(node).outlineStyle !== 'none';
        """, status_focus, label)

    browser.run("""
        const [lessonId, text] = arguments;
        const bridge = window.__TAURI__;
        const probe = window.studyTranslationProbe = {retries: []};
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const request = args?.request;
            const payload = request?.payload;
            if (request?.operation !== 'sentenceTranslations' || payload.source?.selection?.lessonId !== lessonId)
                return bridge.core.invoke(command, args);
            const row = {index: payload.indexes[0], state: 'failed', text: null, provenance: null};
            if (!payload.retry) return [row];
            probe.retries.push({indexes: payload.indexes, reference: payload.reference, selection: payload.source.selection});
            return new Promise(resolve => {
                probe.release = () => {
                    delete probe.release;
                    resolve([{...row, state: 'ready', text, provenance: {kind: 'localModel'}}]);
                };
            });
        }}};
    """, address['lessonId'], translated)
    browser.size(1320, 880)
    click('[data-action="nav-practice"]', CHINESE['practice'])
    click(f'[data-lesson="{address["lessonId"]}"]', title)
    click('[data-action="start"]', CHINESE['start'])
    wait_for(lambda: point('[data-action="focus"]', CHINESE['focus']), 'active imported article')
    browser.keys('wa')
    saved = wait_for(lambda: current if (current := browser.engine('open', address)['checkpoint'])['typed'] == 'wa' else None,
                     'saved input before translation retry')
    if web:
        tab_to(browser, web, '[data-action="study-sentence"]', current_label, reverse=True, max_steps=48)
        browser.keys('\ue007')
    else:
        if not label_point(browser, locate_label):
            click('[data-action="study-sentence"]', current_label)
        click(toggle, toggle_label)
        wait_for(lambda: not label_point(browser, retry_label), 'close translation before keyboard traversal')
        click(toggle, toggle_label)
    for width, height, layout in [(1320, 880, 'wide'), *([] if widescreen_only else [(430, 920, 'portrait')])]:
        browser.size(width, height)
        wait_for(lambda: browser.run('return innerWidth === arguments[0];', width), 'translation retry viewport')
        if layout == 'portrait':
            focus_x11_window(width, height)
            tab_to(browser, web, toggle, toggle_label, exact=True, max_steps=45)
            browser.keys('\ue007\ue007')
        tab_to(browser, web, retry_button, retry_label, max_steps=45)
        time.sleep(.25)
        browser.screenshot(snapshots / f'{frontend}-study-translation-retry-{layout}.png')
        browser.keys('\ue007')
        wait_for(lambda: browser.run('return !!studyTranslationProbe.release;'), 'one explicit translation request')
        wait_for(lambda: focused_translation(pending_label), 'pending sentence translation keeps focus')
        browser.run('studyTranslationProbe.release();')
        wait_for(lambda: focused_translation(translated), 'recovered sentence translation keeps focus')
        assert_practice_position(saved, browser.engine('open', address)['checkpoint'], 0)
    retries = browser.run('return studyTranslationProbe.retries;')
    assert len(retries) == (1 if widescreen_only else 2) and all(
        request['indexes'] == [0] and request['reference'] == 'zh-CN'
        and request['selection']['lessonId'] == address['lessonId']
        and request['selection']['revision'] == address['revision'] for request in retries
    ), retries
    print(f'{frontend}: scoped sentence translation retry keeps pending and ready focus and resumes the pinned input', flush=True)


def check_kanji_reference(browser, frontend, snapshots, widescreen_only):
    web = frontend == 'web'
    selection = {'trackId': 'ja-zh-CN', 'lessonId': 'soseki-cat-opening', 'revision': 1}
    supported = browser.engine('library')['packRevision'] >= 26
    title = CATALOG['practice.kanji_reference']
    close_lookup = CATALOG['practice.focus.close_lookup']
    section = '.words [data-kanji-reference]'
    cat = '\u732b'
    opening_word = '\u543e\u8f29'
    cat_values = ('11 \u753b', '\u30d3\u30e7\u30a6', '\u306d\u3053', 'cat')

    def checkpoint():
        return browser.engine('open', selection)['checkpoint']

    def shown(selector, label):
        if web:
            return browser.run('return !!document.querySelector(arguments[0])?.getClientRects().length;', selector)
        return label_point(browser, label)

    def click(selector, label):
        if web:
            wait_for(lambda: shown(selector, label), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    start = '[data-action="start"]'
    focus = '[data-action="focus"]'
    click('[data-lesson="soseki-cat-opening"]', CHINESE['cat'])
    wait_for(lambda: shown(start, CHINESE['start']) or shown(focus, CHINESE['focus']), 'opened Aozora lesson')
    if shown(start, CHINESE['start']):
        click(start, CHINESE['start'])
    wait_for(lambda: shown(focus, CHINESE['focus']), 'active Standard Study')

    opening_line = browser.engine('open', selection)['lesson']['sentences'][0]
    assert [unit['text'] for unit in opening_line['units'][:3]] == [opening_word, '\u306f', cat]
    entries = [browser.engine('lookupKanji', {'selection': selection, 'sentence': 0, 'unit': index})
               for index in range(3)]
    assert entries[1] == {'entries': []}, entries[1]
    if supported:
        assert [entry['character'] for entry in entries[0]['entries']] == list(opening_word), entries[0]
        assert entries[2]['entries'] == [{
            'character': cat, 'strokeCount': 11, 'onReadings': [cat_values[1]],
            'kunReadings': [cat_values[2]], 'nameReadings': [], 'meanings': [cat_values[3]],
        }], entries[2]
        credit = entries[2]['source']
        assert credit['name'] == 'KANJIDIC2' and credit['edition'] == '2026-334', credit
        assert credit['url'].startswith('https://'), credit
    else:
        assert entries == [{'entries': []}] * 3, entries

    def shows_characters(characters, *values):
        if web:
            return browser.run('''
                const [selector, characters, values] = arguments;
                const panel = document.querySelector(selector);
                if (!panel || !panel.querySelector('header').innerText.includes('KANJIDIC2 2026-334')) return false;
                const rows = [...panel.querySelectorAll('[data-kanji-character]')];
                return rows.map(row => row.dataset.kanjiCharacter).join('') === characters &&
                    values.every(value => rows.some(row => row.innerText.includes(value)));
            ''', section, characters, values)
        return (label_point(browser, 'KANJIDIC2 2026-334')
                and all(label_point(browser, value) for value in values))

    if supported:
        wait_for(lambda: shows_characters(opening_word, '7 \u753b'), 'opening word character evidence')
    else:
        wait_for(lambda: shown('.words .kanji-components', CATALOG['practice.kanji_components']), 'legacy kanji components')
        assert not shown(section, title)
    browser.keys('wagahai')
    wait_for(lambda: checkpoint()['unit'] == 1, 'kana particle after the opening word')
    wait_for(lambda: not shown(section, title), 'kana particle has no kanji reference section')
    browser.keys('han')
    partial = wait_for(lambda: saved if (saved := checkpoint())['typed'] == 'n' else None, 'partial cat reading')
    assert partial['unit'] == 2 and partial['errors'] == 0, partial

    if supported:
        wait_for(lambda: shows_characters(cat, *cat_values), 'character evidence for the new current word')
        click('.reading-line.current button[data-action="word"][data-word="0"]', opening_word)
        wait_for(lambda: shows_characters(opening_word, '7 \u753b'), 'character evidence for the inspected word')
        assert_practice_position(partial, checkpoint(), 0)
        click('.reading-line.current button[data-action="word"][data-word="2"]', cat)
        wait_for(lambda: shows_characters(cat, *cat_values), 'character evidence restored for the active word')
    else:
        assert not shown(section, title)

    click('[data-action="focus"]', CHINESE['focus'])
    wait_for(lambda: shown('.shell.focus [data-action="focus"]', CHINESE['exit']), 'Focus Mode')
    assert not shown(section, title)
    click('[data-action="peek"]', CHINESE['lookup'])
    wait_for(lambda: shown('.peek [data-action="close-peek"]', close_lookup), 'Focus word lookup')
    assert not shown(section, title)
    click('.peek [data-action="close-peek"]', close_lookup)
    click('.shell.focus [data-action="focus"]', CHINESE['exit'])
    wait_for(lambda: shown('[data-action="focus"]', CHINESE['focus']), 'returned to Standard Study')
    assert_practice_position(partial, checkpoint(), 0)

    if supported:
        wait_for(lambda: shows_characters(cat, *cat_values), 'retained Standard Study character evidence')
        browser.screenshot(snapshots / f'{frontend}-kanjidic-wide.png')
    if not widescreen_only:
        browser.size(430, 920)
        wait_for(lambda: browser.run('return innerWidth < 768'), 'portrait Study')
        click('[data-action="tab-word"]', CATALOG['practice.word_tab'])
        if supported:
            if web:
                wait_for(lambda: shows_characters(cat, *cat_values), 'portrait character evidence')
                def fits_above_navigation():
                    return browser.run('''
                    const panel = document.querySelector(arguments[0])?.getBoundingClientRect();
                    const navigation = document.querySelector('.shell .rail')?.getBoundingClientRect();
                    return panel && panel.top >= 0 && panel.bottom <= (navigation?.top ?? innerHeight - 68);
                    ''', section)

                def show_complete_reference():
                    if not fits_above_navigation():
                        browser.run('document.querySelector(arguments[0]).scrollIntoView({block: "center"});', section)
                    time.sleep(.25)
                    return fits_above_navigation()

                wait_for(show_complete_reference, 'complete character section above the portrait navigation')
            else:
                browser.run('''
                    document.elementFromPoint(12, 600)?.dispatchEvent(new WheelEvent('wheel', {
                        bubbles: true, clientX: 12, clientY: 600, deltaY: 380,
                    }));
                ''')
            wait_for(lambda: shows_characters(cat, *cat_values), 'portrait character evidence')
            browser.screenshot(snapshots / f'{frontend}-kanjidic-portrait.png')
        else:
            assert not shown(section, title)
        assert_practice_position(partial, checkpoint(), 0)
    if supported:
        portion = browser.engine('beginWorkPortion', {
            'trackId': selection['trackId'], 'workId': 'soseki-i-am-a-cat', 'revision': 2,
            'start': 324, 'end': 325,
        })
        original = browser.engine('open', portion)
        unit = original['lesson']['sentences'][0]['units'][25]
        assert unit['text'] == '\u4ee3\u308b\u4ee3\u308b', unit
        address = {'selection': portion, 'sentence': 0, 'unit': 25}
        data = browser.engine('lookupKanji', address)
        assert [entry['character'] for entry in data['entries']] == ['\u4ee3'], data
        assert browser.engine('lookupKanji', {
            **address, 'selection': {**portion, 'trackId': 'ja-en'},
        }) == data
        assert browser.engine('open', portion)['checkpoint'] == original['checkpoint']
    print(f'{frontend}: verified kanji evidence, Focus and pinned input (pack support: {supported})', flush=True)


def check_focus_mode(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    selection = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    close_lookup = CATALOG["practice.focus.close_lookup"]
    sentence_label = CATALOG["draft.sentence_counter"].format(current=2, total=2)
    error_labels = [
        CATALOG[key].replace("{count, number}", "1")
        for key in ("practice.metrics.errors_compact", "practice.metrics.errors")
    ]

    def shown(selector, label):
        if is_web:
            return browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector)
        return label_point(browser, label)

    def click(selector, label):
        if is_web:
            wait_for(lambda: shown(selector, label), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def checkpoint():
        return browser.engine("open", selection)["checkpoint"]

    def keep_progress(state, *, reset=False):
        saved = checkpoint()
        for key in ("sessionId", "sentence", "accepted", "errors", "complete"):
            assert saved[key] == state[key], (key, state, saved)
        assert saved["sequence"] == state["sequence"] + int(reset), (state, saved)
        assert saved["unit"] == (0 if reset else state["unit"]), (state, saved)
        assert saved["typed"] == ("" if reset else state["typed"]), (state, saved)
        assert saved.get("mistyped", []) == state.get("mistyped", []), (state, saved)

    def focused():
        return shown(".shell.focus button[data-action=focus]", CHINESE["exit"])

    def lookup_open():
        return shown(".shell.focus .peek [data-action=close-peek]", close_lookup)

    def translation_shown(text):
        if is_web:
            return browser.run("""
                return document.querySelector('.passage .translation p')?.textContent === arguments[0];
            """, text)
        return bool(label_point(browser, text))

    def errors_shown():
        return any(shown("#study-errors", label) for label in error_labels)

    def assert_focus_sheet():
        assert focused()
        assert not shown('[data-action="nav-settings"]', CHINESE["settings"])
        assert not shown(".study-sentence-progress", sentence_label)
        assert not errors_shown()
        assert not shown(".inspection .grammar", CATALOG["practice.grammar.current_sentence"])
        assert not shown('.summary-panel, [data-action="overview"]', CHINESE["overview_link"])
        assert shown('.passage [data-action="speak-sentence"]', CATALOG["a11y.read_current_sentence"])
        if is_web:
            assert browser.run("return document.querySelectorAll('.shell.focus .passage').length === 1 && !!document.querySelector('.shell.focus progress');")

    def standard_panel():
        return (
            shown('[data-action="nav-settings"]', CHINESE["settings"])
            and shown(".study-sentence-progress", sentence_label)
            and errors_shown()
            and shown(".inspection .grammar", CATALOG["practice.grammar.current_sentence"])
        )

    def control_focused(selector, label):
        return has_keyboard_focus(browser, is_web, selector, label)

    def tab_to_control(selector, label):
        tab_to(browser, is_web, selector, label)

    click('[data-lesson="soseki-cat-opening"]', CHINESE["cat"])
    click('[data-action="start"]', CHINESE["start"])
    wait_for(lambda: shown('[data-action="focus"]', CHINESE["focus"]), "Standard Study")
    browser.keys("wagahaihanekodearu")
    first = wait_for(lambda: (s if (s := checkpoint())["sentence"] == 1 else None), "completed first sentence")
    assert first["accepted"] > 0 and first["errors"] == 0, first
    browser.keys("xn")
    partial = wait_for(lambda: (s if (s := checkpoint())["typed"] == "n" and s["errors"] == 1 else None),
                       "partial next sentence after one rejected key")
    assert partial["unit"] == 0 and partial["sentence"] == 1 and partial["sessionId"], partial

    second_line = browser.engine("open", selection)["lesson"]["sentences"][1]
    headword = second_line["units"][0]["text"]
    translation = second_line["translations"]["zh-CN"]
    word = browser.engine("speak", {"selection": selection, "sentence": 1, "unit": 0})
    sentence = browser.engine("speak", {"selection": selection, "sentence": 1})
    gloss = browser.engine("lookup", {"selection": selection, "sentence": 1, "unit": 0})[0]["gloss"]
    assert word.startswith("data:audio/wav;base64,UklGR") and word != sentence
    browser.run("""
        window.typologueFocusPlayback = {original: HTMLMediaElement.prototype.play, clips: []};
        HTMLMediaElement.prototype.play = function (...args) {
            if (this.src.startsWith('data:audio/wav;base64,UklGR')) {
                window.typologueFocusPlayback.clips.push(this.src);
                return Promise.resolve();
            }
            return window.typologueFocusPlayback.original.apply(this, args);
        };
    """)
    try:
        sizes = [("wide", (1320, 880)), *([] if widescreen_only else [("portrait", (430, 920))])]
        for layout, dimensions in sizes:
            browser.size(*dimensions)
            wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", layout == "portrait"),
                     f"{layout} Study viewport")
            wait_for(standard_panel, "Standard Study counters, navigation and grammar")
            translation_enabled = layout == "wide"
            wait_for(lambda: translation_shown(translation), "enabled Standard translation")
            if not translation_enabled:
                click('[data-action="translation"]', CATALOG["draft.translation"])
                wait_for(lambda: not translation_shown(translation), "disabled Standard translation")
            click('[data-action="focus"]', CHINESE["focus"])
            wait_for(focused, "Focus Mode")
            assert_focus_sheet()
            keep_progress(partial)

            if layout == 'portrait':
                click('.type-action', CATALOG['draft.type'])
                if is_web:
                    wait_for(lambda: browser.run("return document.activeElement?.id === 'typing-input';"),
                             'explicit typing action focuses the direct-input editor')
                browser.keys('\ue004')
            else:
                click('[data-action="retry-sentence"]', CATALOG["practice.retry_sentence"])
            wait_for(lambda: checkpoint()["sequence"] > partial["sequence"], "retry is committed")
            keep_progress(partial, reset=True)
            assert_focus_sheet()
            browser.keys("na")
            partial = wait_for(lambda: (s if (s := checkpoint())["typed"] == "na" else None),
                               "input resumes in the retried sentence")
            browser.screenshot(snapshot_dir / f"{frontend}-focus-controls-{layout}.png")

            click('[data-action="peek"]', CHINESE["lookup"])
            wait_for(lookup_open, "transient word lookup")
            if is_web:
                assert browser.run("""
                    const close = document.querySelector('.peek [data-action=close-peek]');
                    return close.getAttribute('aria-label') === arguments[0]
                        && close.title === arguments[0] && !!close.querySelector('svg')
                        && close.closest('.passage') !== null;
                """, close_lookup)
            browser.screenshot(snapshot_dir / f"{frontend}-focus-lookup-controls-{layout}.png")
            click('.peek [data-action="close-peek"]', close_lookup)
            wait_for(lambda: focused() and not lookup_open(), "lookup close control keeps Focus")
            keep_progress(partial)

            click('.unit.active button[data-action="word"]', headword)
            wait_for(lookup_open, "current word opens the same lookup")
            if is_web:
                assert browser.run("return document.querySelector('.peek .panel-header h2').textContent;") == headword
            keep_progress(partial)
            browser.run("window.typologueFocusPlayback.clips.length = 0;")
            browser.chord("\ue00a", "w")
            wait_for(lambda: browser.run("""
                const clips = window.typologueFocusPlayback.clips;
                return clips.length === 1 && clips[0] === arguments[0];
            """, word), "Alt+W plays the current word's clip")
            assert_focus_sheet()
            browser.chord("\ue00a", "t")
            assert focused() and lookup_open()
            keep_progress(partial)

            word_speaker = '.peek [data-action="speak-word"]'
            speaker_label = CATALOG["a11y.read_current_word"]
            if is_web:
                x, y = browser.run("""
                    document.querySelector('#typing-input').focus({preventScroll: true});
                    const speaker = document.querySelector(arguments[0]);
                    speaker.scrollIntoView({block: 'nearest'});
                    const box = speaker.getBoundingClientRect();
                    return [Math.round(box.left + box.width / 2), Math.round(box.top + box.height / 2)];
                """, word_speaker)
                browser.remote("POST", "/actions", {"actions": [{
                    "type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
                    "actions": [{"type": "pointerMove", "duration": 0, "x": x, "y": y}],
                }]})
                wait_for(lambda: browser.run("""
                    const tooltip = document.querySelector('.speaker-tooltip');
                    return document.activeElement?.id === 'typing-input'
                        && tooltip && !tooltip.hidden && tooltip.textContent.startsWith(arguments[0]);
                """, speaker_label), "hovered lookup speaker tooltip while the typing input owns focus")
                browser.keys("\ue00c")
                assert focused() and lookup_open(), "speaker Escape keeps the lookup while typing has focus"
                assert browser.run("""
                    return document.activeElement?.id === 'typing-input'
                        && document.querySelector('.speaker-tooltip')?.hidden;
                """), "speaker Escape dismisses the tooltip without moving input focus"
                keep_progress(partial)
                browser.remote("POST", "/actions", {"actions": [{
                    "type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
                    "actions": [{"type": "pointerMove", "duration": 0, "x": 2, "y": 2}],
                }]})
                browser.run("document.querySelector('.peek [data-action=close-peek]').focus({preventScroll: true});")
            tab_to(browser, is_web, word_speaker, speaker_label, exact=True)
            if is_web:
                wait_for(lambda: browser.run("""
                    const tooltip = document.querySelector('.speaker-tooltip');
                    return tooltip && !tooltip.hidden && tooltip.textContent.startsWith(arguments[0]);
                """, speaker_label), "focused lookup speaker tooltip")
            else:
                # Flutter paints the tooltip rather than exposing it to the web semantics tree.
                time.sleep(.3)
            browser.keys("\ue00c")
            assert focused() and lookup_open(), "speaker Escape keeps Focus and its lookup open"
            assert control_focused(word_speaker, speaker_label)
            if is_web:
                wait_for(lambda: browser.run("return document.querySelector('.speaker-tooltip')?.hidden;"),
                         "Escape dismisses the lookup speaker tooltip")
            else:
                time.sleep(.3)
            keep_progress(partial)

            browser.keys("\ue00c")
            wait_for(lambda: focused() and not lookup_open(), "Esc closes the lookup after the tooltip")
            keep_progress(partial)
            browser.keys("\ue00c")
            wait_for(lambda: not focused() and standard_panel(), "Esc restores Standard Study from Focus")
            assert translation_shown(translation) == translation_enabled, "Focus changed the Standard translation setting"
            keep_progress(partial)
            browser.screenshot(snapshot_dir / f"{frontend}-focus-return-{layout}.png")

            mode = '[data-study-focus="mode"]'
            lookup = '[data-study-focus="lookup"]'
            close = '[data-study-focus="close-lookup"]'
            active_word = '.current .unit.active button[data-action="word"]'
            tab_to_control(mode, CHINESE['focus'])
            browser.keys(" ")
            wait_for(focused, "Space activates the focused mode button")
            keep_progress(partial)
            wait_for(lambda: control_focused(mode, CHINESE['exit']), "mode switch keeps keyboard focus")
            tab_to_control(lookup, CHINESE['lookup'])
            browser.keys("\ue007")
            wait_for(lambda: control_focused(close, close_lookup), "keyboard lookup focuses its close control")
            browser.keys("\ue007")
            wait_for(lambda: not lookup_open() and control_focused(lookup, CHINESE['lookup']), "close returns focus to Lookup")
            keep_progress(partial)

            tab_to_control(active_word, headword)
            browser.run("""
                const bridge = window.__TAURI__;
                const invoke = bridge.core.invoke.bind(bridge.core);
                const gate = window.typologueLookupGate = {bridge, pending: [], released: false};
                window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
                    if (args?.request?.operation !== 'lookup' || gate.released) return invoke(command, args);
                    return new Promise(resolve => gate.pending.push(resolve))
                        .then(() => invoke(command, args));
                }}};
            """)
            try:
                browser.keys("\ue007")
                wait_for(lambda: lookup_open() and control_focused(close, close_lookup), "word opens before its definition arrives")
                wait_for(lambda: browser.run("return typologueLookupGate.pending.length;"), "word definition held by test bridge")
                browser.keys("m")
                partial = wait_for(lambda: (s if (s := checkpoint())["typed"] == "nam" else None), "type while lookup control has focus")
                wait_for(lambda: control_focused(close, close_lookup), "practice save retains lookup focus")
                browser.run("""
                    typologueLookupGate.released = true;
                    typologueLookupGate.pending.splice(0).forEach(resolve => resolve());
                """)
                wait_for(lambda: browser.run("return document.querySelector('.peek')?.innerText.includes(arguments[0]);", gloss)
                         if is_web else label_point(browser, gloss), "definition arrives in the open lookup")
                wait_for(lambda: control_focused(close, close_lookup), "definition update retains the close control")
                if is_web:
                    def visible_focus():
                        state = browser.run("""
                            const control = document.activeElement;
                            return {marked: control.hasAttribute('data-study-keyboard-focus'),
                                key: control.dataset.studyFocus, focus: control.matches(':focus'),
                                visible: control.matches(':focus-visible'), outline: getComputedStyle(control).outlineStyle,
                                active: document.hasFocus()};
                        """)
                        if state['outline'] != 'none':
                            return True
                        raise RuntimeError(f'close control keyboard focus style {state}')

                    wait_for(visible_focus, 'visible keyboard focus on the close control')
                browser.screenshot(snapshot_dir / f"{frontend}-focus-lookup-keyboard-{layout}.png")
            finally:
                browser.run("""
                    const gate = window.typologueLookupGate;
                    gate.pending.splice(0).forEach(resolve => resolve());
                    window.__TAURI__ = gate.bridge;
                    delete window.typologueLookupGate;
                """)
            browser.keys("\ue00c")
            wait_for(lambda: not lookup_open() and control_focused(active_word, headword), "Esc returns focus to the word that opened lookup")
            browser.keys("\ue00c")
            wait_for(lambda: standard_panel() and control_focused(mode, CHINESE['focus']), "Esc returns focus to the Standard Study mode button")
            keep_progress(partial)
    finally:
        browser.run("""
            HTMLMediaElement.prototype.play = window.typologueFocusPlayback.original;
            delete window.typologueFocusPlayback;
        """)
    print(f"{frontend} Focus Mode: keyboard focus, retry, lookup, word audio and return preserve the saved run", flush=True)


def check_shortcuts(browser, frontend, snapshot_dir, widescreen_only):
    is_web = frontend == "web"
    alt = "\ue00a"
    skip = CATALOG["settings.shortcuts.skip_word"]
    shortcuts_title = CATALOG["settings.shortcuts.title"]
    edit_selector = '[data-shortcut="skipWord"]'

    def click(selector, label):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def visible(text):
        if is_web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def saved_skip():
        return browser.run("return JSON.parse(localStorage.getItem('study-preferences-v1'))?.shortcuts?.skipWord")

    def snap(state):
        time.sleep(.25)
        browser.screenshot(snapshot_dir / f"{frontend}-shortcuts-{state}.png")

    def open_settings():
        click('[data-action="nav-settings"]', CHINESE["settings"])
        wait_for(lambda: visible(shortcuts_title), "shortcut settings entry")
        click('[data-action="shortcuts"]', shortcuts_title)
        wait_for(lambda: visible(skip), "shortcut list")

    def edit_skip():
        click(edit_selector, skip)
        wait_for(lambda: visible(CATALOG["settings.shortcuts.new_shortcut"]), "shortcut capture field")

    open_settings()
    snap("wide")
    edit_skip()
    browser.chord(alt, "w")
    wait_for(lambda: visible(CATALOG["settings.shortcuts.conflict"]), "conflicting shortcut rejected")
    browser.keys("x")
    wait_for(lambda: visible(CATALOG["settings.shortcuts.reserved"]), "unmodified shortcut rejected")
    browser.chord(alt, "j")
    snap("capture-wide")
    click('[data-action="shortcut-cancel"]', CATALOG["common.cancel"])
    assert saved_skip() in (None, "Alt+KeyN")
    if is_web:
        assert browser.run("return document.activeElement.dataset.shortcut") == "skipWord"

    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait shortcut list")
        snap("portrait")
    edit_skip()
    browser.chord(alt, "j")
    if not widescreen_only:
        snap("capture-portrait")
    cancel_selector = '[data-action="shortcut-cancel"]'
    save_selector = '[data-action="shortcut-save"]'
    cancel_label = CATALOG["common.cancel"]
    save_label = CHINESE["save"]

    def save_by_keyboard():
        browser.keys("\ue004")
        wait_for(lambda: has_keyboard_focus(browser, is_web, cancel_selector, cancel_label),
                 "Tab leaves the captured chord and focuses Cancel")
        browser.keys("\ue004")
        wait_for(lambda: has_keyboard_focus(browser, is_web, save_selector, save_label),
                 "Tab focuses enabled Save with the captured chord")
        browser.keys("\ue007")

    saved = browser.engine("getStudyPreferences", {"language": "ja"})
    bindings = {**saved["shared"]["shortcuts"], "speakWord": "Alt+KeyK"}
    browser.engine("updateStudyPreferences", {"scope": "shared", "expectedVersion": saved["version"],
                                               "changes": {"shortcuts": bindings}})
    save_by_keyboard()
    wait_for(lambda: visible(CATALOG["settings.preferences_changed"]), "stale settings keep the editor open")
    assert saved_skip() in (None, "Alt+KeyN")
    save_by_keyboard()
    wait_for(lambda: saved_skip() == "Alt+KeyJ", "retry saved the captured shortcut")
    wait_for(lambda: has_keyboard_focus(browser, is_web, edit_selector, skip), "focus the edited shortcut row")
    assert browser.engine("getStudyPreferences", {"language": "ja"})["shared"]["shortcuts"]["speakWord"] == "Alt+KeyK"
    click('[data-action="nav-practice"]', CHINESE["practice"])
    click('[data-lesson="soseki-cat-opening"]', CHINESE["cat"])
    click('[data-action="start"]', CHINESE["start"])
    wait_for(lambda: visible(CHINESE["focus"]), "study is open")
    if not widescreen_only:
        click('[data-action="type"]', CATALOG["draft.type"])
    selected = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}

    def checkpoint():
        return browser.engine("open", selected)["checkpoint"]

    browser.keys("w")
    partial = wait_for(lambda: (state := checkpoint())["typed"] == "w" and state, "partial word")
    browser.chord(alt, "n")
    assert checkpoint()["sequence"] == partial["sequence"]
    browser.chord(alt, "j")
    skipped = wait_for(lambda: (state := checkpoint())["unit"] == 1 and state, "rebound skip")
    assert skipped["skipped"] == [[0, 0]] and skipped["accepted"] == partial["accepted"]
    browser.keys("\ue004")
    retried = wait_for(lambda: (state := checkpoint()).get("sentenceRetried") and state, "retry sentence")
    assert retried["unit"] == 0 and retried["typed"] == "" and retried["accepted"] == partial["accepted"]
    browser.keys("wagahai")
    wait_for(lambda: (state := checkpoint())["unit"] == 1 and not state.get("skipped"), "typed unit supersedes skip")
    if not widescreen_only:
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen settings return")
        time.sleep(.2)
    open_settings()
    click('[data-action="shortcuts-reset"]', CATALOG["settings.shortcuts.reset"])
    wait_for(lambda: saved_skip() == "Alt+KeyN", "restored shortcut defaults")
    print(f"{frontend} keyboard shortcuts: capture, conflict, cancel, rebind, retry, skip and restore", flush=True)


def check_dark_mode(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    wide = (1320, 880)
    portrait = (450, 820)
    selection = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}

    def click(selector, label, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button)

    def size(dimensions):
        browser.size(*dimensions)
        wait_for(lambda: browser.run("return (innerWidth >= 768) === arguments[0];", dimensions == wide),
                 "appearance viewport")

    def snap(state):
        time.sleep(.3)
        browser.screenshot(snapshots / f"{frontend}-dark-{state}.png")

    def theme():
        return browser.run("return document.documentElement.dataset.theme;")

    def mode():
        return browser.run("return JSON.parse(localStorage.getItem('study-preferences-v1'))?.appearance;")

    def system_theme():
        return browser.run("return matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';")

    def show_settings(current):
        click('[data-action="nav-settings"]', CHINESE["settings"])
        if web:
            wait_for(lambda: browser.run("return document.querySelector('#appearance-select')?.value") == current,
                     "current appearance control")
        else:
            wait_for(lambda: label_point(browser, CATALOG[f"settings.appearance.{current}"]), "current appearance control")

    def choose(current, new):
        if web:
            browser.run("""
                const select = document.querySelector('#appearance-select');
                select.value = arguments[0];
                select.dispatchEvent(new Event('change', {bubbles: true}));
            """, new)
        else:
            flutter_click(browser, CATALOG[f"settings.appearance.{current}"])
            flutter_click(browser, CATALOG[f"settings.appearance.{new}"])
        wait_for(lambda: mode() == new and theme() == (system_theme() if new == "system" else new),
                 "saved " + new + " appearance")

    def checkpoint():
        return browser.engine("open", selection)["checkpoint"]

    wait_for(lambda: theme() == system_theme(), "initial system appearance")
    show_settings("system")
    choose("system", "dark")
    snap("settings-wide")
    if not widescreen_only:
        size(portrait)
        snap("settings-portrait")
        size(wide)

    click('[data-action="shortcuts"]', CATALOG["settings.shortcuts.title"])
    click('[data-shortcut="skipWord"]', CATALOG["settings.shortcuts.skip_word"])
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector('.shortcut-dialog[open]');"), "dark shortcut dialog")
    else:
        wait_for(lambda: label_point(browser, CATALOG["settings.shortcuts.new_shortcut"]), "dark shortcut dialog")
    snap("dialog-wide")
    click('[data-action="shortcut-cancel"]', CATALOG["common.cancel"])

    browser.run("location.reload();")
    wait_for(lambda: theme() == "dark" and mode() == "dark", "dark after reload")
    click('[data-action="nav-practice"]', CHINESE["practice"])
    click('[data-lesson="soseki-cat-opening"]', CHINESE["cat"], button=True)
    click('[data-action="start"]', CHINESE["start"])
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');"), "dark study")
    else:
        wait_for(lambda: label_point(browser, CHINESE["focus"]), "dark study")
    browser.keys("w")
    accepted = wait_for(lambda: (state := checkpoint())["typed"] == "w" and state, "typed in dark study")
    snap("study-wide")
    if not widescreen_only:
        size(portrait)
        snap("study-portrait")
    click('[data-action="focus"]', CHINESE["focus"])
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector('.shell.focus');"), "dark Focus Mode")
    else:
        wait_for(lambda: label_point(browser, CHINESE["exit"]), "dark Focus Mode")
    snap("focus-wide" if widescreen_only else "focus-portrait")
    assert checkpoint()["typed"] == accepted["typed"]
    browser.keys("\ue00c")
    size(wide)
    show_settings("dark")
    choose("dark", "light")
    choose("light", "system")
    assert checkpoint()["typed"] == accepted["typed"]
    print(f"{frontend} appearance: system tracking, dark and light overrides, restart, study and Focus", flush=True)


def check_planning_and_import(browser, frontend, snapshots, library, widescreen_only):
    web = frontend == "web"
    catalog = CATALOG
    estimate = catalog['settings.daily.estimated_minute_range']
    def click(selector, key, button=False):
        if web:
            wait_for(lambda: browser.run('return !!document.querySelector(arguments[0]);', selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, catalog[key], button=button)
    def visible(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)
    def snap(key):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{key}.png")
    click('[data-action="nav-settings"]', 'nav.settings')
    daily_entry = '[data-action="daily"]'
    daily_label = catalog['settings.daily.title']
    tab_to(browser, web, daily_entry, daily_label, max_steps=45)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="daily-back"]', catalog['common.back']),
             'focused daily editor Back')
    wait_for(lambda: visible(estimate.replace('{min, number}', '6').replace('{max, number}', '8')), 'baseline time estimate')
    snap('daily-wide')
    if web:
        browser.click('#daily-number')
    else:
        point = wait_for(lambda: browser.run("""
            const field = document.querySelector('[flt-semantics-identifier="daily-study-quantity"]');
            const box = field?.getBoundingClientRect();
            return box?.width && box.height ? [Math.round(box.left + box.width / 2),
                                               Math.round(box.top + box.height / 2)] : null;
        """), 'daily target field')
        browser.pointer(*point)
        wait_for(lambda: browser.run("""
            let field = document.activeElement;
            while (field?.shadowRoot?.activeElement) field = field.shadowRoot.activeElement;
            return field?.matches('input, textarea');
        """), 'focused daily target field')
    browser.chord('\ue009', 'a')
    browser.keys('12.5')
    wait_for(lambda: visible(catalog['settings.daily.invalid_target']), 'fractional amount rejected')
    if web:
        assert browser.run("return document.querySelector('[data-action=save-daily]').disabled;")
    browser.chord('\ue009', 'a')
    browser.keys('300')
    wait_for(lambda: visible(estimate.replace('{min, number}', '8').replace('{max, number}', '10')), 'recalculated duration')
    click('[data-action="save-daily"]', 'common.save', button=not web)
    def target_saved():
        return browser.engine("library")["dailyStudyTargets"].get("ja", {}).get("quantity") == 300
    wait_for(target_saved, 'language target persisted')
    wait_for(lambda: has_keyboard_focus(browser, web, daily_entry, daily_label), 'focus restored to Settings daily amount')
    work = current_work(library, "soseki-i-am-a-cat")
    plan = browser.engine("previewStudyPortion", {
        "trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"],
    })["preview"]
    assert (plan["targetQuantity"], plan["targetUnit"]) == (300, "characters")
    click('[data-action="nav-discover"]', 'nav.discover')
    click('[data-action="open-import"]', 'import.article.import_text')
    wait_for(lambda: visible(catalog['import.article.original']), 'paste form')
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), 'portrait')
        snap('import-paste-portrait')
    else:
        snap('import-paste-wide')
    click('[data-action="import-file"]', 'import.article.local_file')
    wait_for(lambda: visible(catalog['import.article.choose_article_file']), 'file picker')
    snap('import-file-wide' if widescreen_only else 'import-file-portrait')
    click('[data-action="import-text"]', 'import.article.paste_text')
    if web:
        browser.click('#import-title')
    else:
        flutter_click(browser, catalog['import.article.article_title'])
        wait_for(lambda: browser.run("return document.activeElement?.matches('input, textarea');"),
                 'focused Flutter article title')
    browser.keys('Offline Import Check')
    if web:
        browser.click('#import-text')
    else:
        flutter_click(browser, catalog['import.article.original'])
    if web:
        choose_web_language(browser, "#import-language", "en")
        browser.click('#import-text')
    else:
        flutter_click(browser, catalog['language.learning_language'])
        flutter_click(browser, catalog['language.name.en'])
        flutter_click(browser, catalog['import.article.original'])
        wait_for(lambda: browser.run("return document.activeElement?.matches('input, textarea');"),
                 'focused Flutter article text')
    browser.keys('I am Pete.')
    if web:
        browser.click('#article-import button[type=submit]')
    else:
        flutter_click(browser, catalog['import.article.title'], button=True)
    wait_for(lambda: visible('Offline Import Check'), 'imported overview')
    items = browser.engine('library')['lessons']
    article = next(x for x in items if x['title'] == 'Offline Import Check')
    assert article['source'] == 'local-text', article
    rec = browser.engine('loadArticle', {'articleId': article['id']})
    assert rec['body'] == 'I am Pete.' and rec['lesson']['target'] == 'en', rec
    click('[data-action="start"]', 'practice.begin')
    wait_for(lambda: visible(catalog['practice.focus.title']), 'start imported practice')
    browser.keys('I')
    chosen = {'trackId': 'en-zh-CN', 'lessonId': article['id'], 'revision': article['revision']}
    wait_for(lambda: browser.engine('open', chosen)['checkpoint']['accepted'] == 1, 'typed imported article')
    click('[data-action="nav-resources"]', 'nav.resources')
    wait_for(lambda: visible(catalog['resources.language_packs']), 'measured resource cards')
    click('[data-action="storage-overview"]', 'storage.title')
    wait_for(lambda: visible(catalog['storage.used_by_app']), 'storage totals')
    stats = browser.engine('getStorageOverview')
    assert stats['totalBytes'] == sum(stats['categories'].values()), stats
    assert stats['categories']['languagePack'] > 0 and stats['categories']['voicePack'] > 0, stats
    if not widescreen_only:
        snap('storage-portrait')
    browser.size(1320, 880)
    wait_for(lambda: browser.run("return innerWidth >= 768"), 'widescreen')
    snap('storage-wide')
    click('[data-entry="other"]', 'storage.view_other_local_data')
    wait_for(lambda: visible(catalog['storage.saved_article_text']), 'other local data details')
    snap('storage-other-wide')
    click('[data-action="nav-settings"]', 'nav.settings')
    click('[data-action="feed-settings"]', 'settings.news_sources')
    wait_for(lambda: visible('BBC News World'), 'feed registry')
    click('[data-action="feed-edit"]:not([data-feed-id])', 'settings.feeds.add', button=not web)
    if web:
        browser.click('#feed-name')
    else:
        flutter_click(browser, catalog['settings.feeds.name'])
    browser.keys('Example feed')
    if web:
        browser.click('#feed-url')
    else:
        flutter_click(browser, catalog['settings.feeds.url'])
    browser.keys('https://example.com/reading.xml')
    if web:
        browser.click('#feed-editor button[type=submit]')
    else:
        flutter_click(browser, catalog['common.save'], button=True)
    wait_for(lambda: visible('Example feed'), 'saved source')
    feeds = browser.engine('listFeeds', {'language': 'ja'})
    saved = next((feed for feed in feeds if feed['name'] == 'Example feed'), None)
    assert saved and saved['url'] == 'https://example.com/reading.xml', feeds

    def hold_discover_sources():
        browser.run("""
            const bridge = window.__TAURI__;
            const pending = [];
            let released = false;
            window.releaseDiscoverSources = null;
            window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
                const result = await bridge.core.invoke(command, args);
                if (released || args?.request?.operation !== 'listFeeds' || args.request.payload?.language !== 'ja') return result;
                return new Promise(resolve => {
                    pending.push(() => resolve(result));
                    window.releaseDiscoverSources = () => {
                        released = true;
                        window.__TAURI__ = bridge;
                        window.releaseDiscoverSources = null;
                        pending.forEach(release => release());
                    };
                });
            }}};
        """)

    def wait_for_source_reply():
        wait_for(lambda: browser.run('return !!window.releaseDiscoverSources;'), 'delayed discovery source reply')

    def release_sources():
        browser.run('window.releaseDiscoverSources();')

    def chooser_open():
        if web:
            return browser.run('return !!document.querySelector(".discover-filter-dialog[open]");')
        return visible(catalog['discover.filter_sources'])

    hold_discover_sources()
    click('[data-action="nav-discover"]', 'nav.discover')
    if web:
        choose_web_language(browser, '#learning-select', 'ja')
    elif label_point(browser, catalog['language.name.en'], button=True):
        flutter_click(browser, catalog['language.name.en'], button=True)
        flutter_click(browser, catalog['language.name.ja'])
    wait_for_source_reply()
    if web:
        browser.click('#discover-query')
    else:
        flutter_click(browser, catalog['discover.search_or_url'])
    browser.keys('Typologue-no-such-title')
    wait_for(lambda: visible(catalog['discover.empty']), 'filtered empty list')
    click('[data-action="discover-filter"]', 'discover.all_sources', button=True)
    wait_for(chooser_open, 'source filter opens before its catalog reply')
    all_choice = '.discover-filter-dialog button[value="source:"]'
    all_label = catalog['discover.all_sources']
    wait_for(lambda: has_keyboard_focus(browser, web, all_choice, all_label, exact=True),
             'current source has keyboard focus before the catalog reply')
    if web:
        source_choice = f'.discover-filter-dialog button[value="source:{saved["id"]}"]'
        assert not browser.run('return !!document.querySelector(arguments[0]);', source_choice)
        release_sources()
        wait_for(lambda: browser.run('return !!document.querySelector(arguments[0]);', source_choice),
                 'arriving source appears in the open chooser')
        assert has_keyboard_focus(browser, web, all_choice, all_label, exact=True)
        browser.click(source_choice)
        browser.click('[data-action="discover-filter"]')
        browser.click('.discover-manage-sources')
        wait_for(lambda: visible('Example feed'), 'managed source list')
        browser.click('[data-action="feed-settings-back"]')
        wait_for(lambda: browser.run("""
            return document.querySelector(arguments[0])?.getAttribute('aria-pressed') === 'true';
        """, source_choice), 'selected source restored in the chooser')
        browser.click('.discover-filter-dialog button[value="cancel"]')
        assert browser.run('return document.querySelector("#discover-query").value') == 'Typologue-no-such-title'
    else:
        assert not visible('Example feed')
        release_sources()
        wait_for(lambda: visible('Example feed'), 'arriving source appears in the open chooser')
        assert has_keyboard_focus(browser, web, all_choice, all_label, exact=True)
        flutter_click(browser, 'Example feed')
        wait_for(lambda: not chooser_open() and has_keyboard_focus(
            browser, False, '[data-action="discover-filter"]', 'Example feed', exact=True),
            'choosing a source restores focus to its filter')
        browser.keys('\ue007')
        wait_for(chooser_open, 'keyboard reopens the source chooser')
        flutter_click(browser, catalog['discover.manage_sources'], button=True)
        wait_for(lambda: visible('Example feed'), 'managed source list')
        hold_discover_sources()
        flutter_click(browser, catalog['common.back'], button=True)
        wait_for_source_reply()
        wait_for(chooser_open, 'source chooser restored while its catalog reloads')
        release_sources()
        browser.keys('\ue00c')
        wait_for(lambda: not chooser_open(), 'one Escape closes the restored source chooser')
        wait_for(lambda: label_point(browser, 'Example feed', button=True), 'filter retained after managing sources')
    print(f'{frontend}: feed preferences and discovery search verified', flush=True)
    print(f'{frontend}: storage totals and details verified', flush=True)
    print(f'{frontend}: daily estimate and saved target, import UI, and typed imported article', flush=True)


def use_x11_file_picker(title, path=None):
    """Send keys to the named GTK picker on the isolated smoke-test display."""
    import ctypes as c

    x11 = c.CDLL("libX11.so.6")
    xtest = c.CDLL("libXtst.so.6")
    display_type, window_type = c.c_void_p, c.c_ulong
    window_pointer = c.POINTER(window_type)

    def api(lib, name, result, *arguments):
        function = getattr(lib, name)
        function.restype = result
        function.argtypes = arguments
        return function

    open_display = api(x11, "XOpenDisplay", display_type, c.c_char_p)
    close_display = api(x11, "XCloseDisplay", c.c_int, display_type)
    root_window = api(x11, "XDefaultRootWindow", window_type, display_type)
    tree = api(x11, "XQueryTree", c.c_int, display_type, window_type,
               window_pointer, window_pointer, c.POINTER(window_pointer), c.POINTER(c.c_uint))
    atom = api(x11, "XInternAtom", c.c_ulong, display_type, c.c_char_p, c.c_int)
    property_value = api(x11, "XGetWindowProperty", c.c_int, display_type, window_type,
                         c.c_ulong, c.c_long, c.c_long, c.c_int, c.c_ulong,
                         c.POINTER(c.c_ulong), c.POINTER(c.c_int), c.POINTER(c.c_ulong),
                         c.POINTER(c.c_ulong), c.POINTER(c.c_void_p))
    free = api(x11, "XFree", c.c_int, c.c_void_p)
    focus = api(x11, "XSetInputFocus", c.c_int, display_type, window_type, c.c_int, c.c_ulong)
    sync = api(x11, "XSync", c.c_int, display_type, c.c_int)
    keysym = api(x11, "XStringToKeysym", c.c_ulong, c.c_char_p)
    keycode = api(x11, "XKeysymToKeycode", c.c_ubyte, display_type, c.c_ulong)
    key_event = api(xtest, "XTestFakeKeyEvent", c.c_int, display_type, c.c_uint, c.c_int, c.c_ulong)

    display = open_display(None)
    if not display:
        raise RuntimeError("Run the backup smoke test with xvfb-run on an isolated X11 display")
    try:
        root = root_window(display)
        name_atom = atom(display, b"_NET_WM_NAME", 0)
        utf8_atom = atom(display, b"UTF8_STRING", 0)

        def find_picker():
            children, count = window_pointer(), c.c_uint()
            if not tree(display, root, c.byref(window_type()), c.byref(window_type()),
                        c.byref(children), c.byref(count)):
                return None
            try:
                for index in range(count.value):
                    window = children[index]
                    value, size = c.c_void_p(), c.c_ulong()
                    property_value(display, window, name_atom, 0, 1024, 0, utf8_atom,
                                   c.byref(c.c_ulong()), c.byref(c.c_int()), c.byref(size),
                                   c.byref(c.c_ulong()), c.byref(value))
                    try:
                        if value and c.string_at(value, size.value).decode("utf-8") == title:
                            return window
                    finally:
                        if value:
                            free(value)
            finally:
                if children:
                    free(children)

        picker = wait_for(find_picker, "GTK file picker")
        focus(display, picker, 1, 0)
        sync(display, 0)

        def send(name, modifier=None):
            key = keycode(display, keysym(name.encode("ascii")))
            if not key:
                raise RuntimeError(f"No X11 key mapping for {name}")
            held = keycode(display, keysym(modifier.encode("ascii"))) if modifier else None
            if held:
                key_event(display, held, 1, 0)
            key_event(display, key, 1, 0)
            key_event(display, key, 0, 0)
            if held:
                key_event(display, held, 0, 0)
            sync(display, 0)

        if path is None:
            send("Escape")
        else:
            send("l", "Control_L")
            time.sleep(.2)
            send("a", "Control_L")
            symbols = {"/": "slash", ".": "period", "-": "minus", "_": "minus"}
            for char in str(path):
                modifier = "Shift_L" if char.isupper() or char == "_" else None
                send(symbols.get(char, char.lower()), modifier)
            time.sleep(.3)
            send("Return")
        wait_for(lambda: find_picker() is None, "closed GTK file picker")
    finally:
        close_display(display)


def check_backup(browser, frontend, snapshots, widescreen_only, temp):
    is_web = frontend == "web"

    def click(selector, key):
        if is_web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), key)
            browser.click(selector)
        else:
            flutter_click(browser, CATALOG[key])

    def visible(key):
        label = CATALOG[key]
        if is_web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def capture(label):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{label}.png")

    def focused(action, key):
        selector = f'[data-backup="{action}"]'
        wait_for(lambda: has_keyboard_focus(browser, is_web, selector, CATALOG[key]), f"focus after {key}")

    selected = {"trackId": "en-zh-CN", "lessonId": "voa-welcome", "revision": 1}
    browser.engine("input", {"selection": selected, "sequence": 0, "key": "z"})
    checkpoint = browser.engine("input", {"selection": selected, "sequence": 1, "key": "i"})["checkpoint"]
    assert checkpoint["mistyped"] == [[0, 0]], checkpoint
    fixture = temp / "restore.zip"
    report = temp / "mistakes.csv"
    invalid = temp / "invalid.zip"
    invalid.write_bytes(b"Invalid backup fixture\n")
    library = browser.engine("library")
    assert library["canChooseStudyBackup"] and library["canSaveStudyExport"]
    click('[data-action="nav-settings"]', "nav.settings")
    entry = '[data-action="backup"]'
    tab_to(browser, is_web, entry, CATALOG["settings.backup_restore"], max_steps=45)
    browser.keys("\ue007")
    focused("back", "common.back")
    wait_for(lambda: visible("settings.backup.export_mistakes"), "backup actions")
    capture("backup-wide")
    save_title = CATALOG["files.save"]
    click('[data-backup="export"]', "settings.backup.export")
    use_x11_file_picker(save_title)
    wait_for(lambda: not visible("settings.backup.saving"), "cancelled native export")
    focused("export", "settings.backup.export")
    assert not fixture.exists()
    click('[data-backup="export"]', "settings.backup.export")
    use_x11_file_picker(save_title, fixture)
    wait_for(lambda: visible("settings.backup.saved"), "saved native ZIP")
    focused("export", "settings.backup.export")
    with zipfile.ZipFile(fixture) as exported:
        assert exported.namelist() == ["manifest.json", "study.sqlite3"]
        assert exported.testzip() is None
        manifest = json.loads(exported.read("manifest.json"))
        assert manifest["version"] == 1
    click('[data-backup="mistakes"]', "settings.backup.export_mistakes")
    use_x11_file_picker(save_title, report)
    wait_for(lambda: visible("settings.backup.saved"), "saved native CSV")
    focused("mistakes", "settings.backup.export_mistakes")
    csv = report.read_bytes()
    assert csv.startswith(b"learning_language,article_id,revision,") and b"voa-welcome" in csv
    changed = browser.engine("restart", {"selection": selected, "sequence": checkpoint["sequence"]})["checkpoint"]
    assert changed["accepted"] != checkpoint["accepted"]
    click('[data-backup="pick"]', "settings.backup.restore")
    use_x11_file_picker(CATALOG["settings.backup.restore"])
    wait_for(lambda: not visible("settings.backup.validating"), "cancelled file picker")
    focused("pick", "settings.backup.restore")
    assert browser.engine("open", selected)["checkpoint"] == changed
    click('[data-backup="pick"]', "settings.backup.restore")
    use_x11_file_picker(CATALOG["settings.backup.restore"], invalid)
    wait_for(lambda: visible("settings.backup.invalid"), "rejected ZIP")
    assert browser.engine("open", selected)["checkpoint"] == changed
    click('[data-backup="pick"]', "settings.backup.restore")
    use_x11_file_picker(CATALOG["settings.backup.restore"], fixture)
    wait_for(lambda: visible("common.validation_passed"), "validated backup confirmation")
    capture("backup-confirm-wide")
    click('[data-backup="cancel"]', "common.cancel")
    wait_for(lambda: not visible("common.validation_passed"), "cancelled backup confirmation")
    focused("pick", "settings.backup.restore")
    assert browser.engine("open", selected)["checkpoint"] == changed
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "backup portrait viewport")
        capture("backup-portrait")
    click('[data-backup="pick"]', "settings.backup.restore")
    use_x11_file_picker(CATALOG["settings.backup.restore"], fixture)
    wait_for(lambda: visible("common.validation_passed"), "second backup confirmation")
    if not widescreen_only:
        capture("backup-confirm-portrait")
    if is_web:
        browser.click('[data-backup="restore"]')
    else:
        flutter_click(browser, CATALOG["settings.backup.restore"], button=True)
    wait_for(lambda: visible("settings.backup.restored"), "completed backup restore")
    focused("pick", "settings.backup.restore")
    assert browser.engine("open", selected)["checkpoint"] == checkpoint
    preferences = browser.run("return JSON.parse(localStorage.getItem('study-preferences-v1'))")
    assert preferences == manifest["preferences"]["study"], preferences
    wait_for(lambda: browser.engine("library")["restoredPreferences"] is None, "acknowledged restore")
    if os.environ.get("DISPLAY"):
        focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))
    tab_to(browser, is_web, '[data-backup="back"]', CATALOG["common.back"], exact=True)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, entry, CATALOG["settings.backup_restore"]),
             "focus on the originating Backup and restore row")
    print(f"{frontend}: native ZIP and CSV save, validated restore, cancellation and preferences", flush=True)


def check_cache_actions(browser, frontend, snapshot_dir, widescreen_only, continue_rebuild):
    is_web = frontend == "web"
    article = "soseki-cat-opening"
    selection = {"trackId": "ja-zh-CN", "lessonId": article, "revision": 1}

    def cache_row():
        return next((entry for entry in browser.engine("getStorageOverview")["entries"]
                     if entry["id"] == f"article:{article}"), None)

    def overview():
        return browser.engine("overviewAnalysis", {"selection": selection, "references": ["zh-CN", "en"]})

    def activate(selector, label):
        if is_web:
            wait_for(lambda: browser.run("const e=document.querySelector(arguments[0]); return !!e && !e.disabled;", selector), selector)
            browser.click(selector)
        else:
            if selector in ('[data-action="cache-confirm"]', '[data-action="cache-cancel"]'):
                wait_for(lambda: label_point(browser, CATALOG["storage.cache.estimated_reclaimed"]), "cache confirmation estimate")
            elif selector == '[data-action="cache-start-rebuild"]':
                wait_for(lambda: label_point(browser, CATALOG["storage.cache.range"]), "rebuild range selector")
            flutter_click(browser, label, button=True)

    def snap(view):
        time.sleep(.25)
        browser.screenshot(snapshot_dir / f"{frontend}-cache-{view}.png")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait cache view")
            time.sleep(.25)
            browser.screenshot(snapshot_dir / f"{frontend}-cache-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen cache view")
            time.sleep(.25)

    wait_for(lambda: overview()["state"] == "ready", "seeded cache")
    initial = cache_row()
    original = browser.engine("open", selection)
    total = len(original["lesson"]["sentences"])
    assert total == 2
    prepared = CATALOG["storage.cache.prepared_sentences"].replace("{total, number}", str(total))

    def wait_prepared(count):
        label = prepared.replace("{current, number}", str(count))
        if is_web:
            wait_for(lambda: browser.run("""
                const progress = document.querySelector('.cache-rebuild progress');
                return progress?.value === arguments[0] && progress.max === arguments[1]
                    && progress.getAttribute('aria-label') === arguments[2];
            """, count, total, label), label)
        else:
            wait_for(lambda: label_point(browser, label), label)

    title = initial["title"]
    activate('[data-action="nav-settings"]', CHINESE["settings"])
    overview_selector = '[data-action="storage-overview"]'
    overview_label = CATALOG["storage.title"]
    back_selector = '[data-action="storage-back"]'
    back_label = CATALOG["common.back"]
    detail_selector = f'[data-action="storage-detail"][data-entry="article:{article}"]'
    detail_label = CATALOG["storage.view_named"].format(name=title)
    tab_to(browser, is_web, overview_selector, overview_label, max_steps=48)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, back_selector, back_label), "storage overview Back")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, overview_selector, overview_label), "storage caller focus")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, back_selector, back_label), "storage overview Back")
    tab_to(browser, is_web, detail_selector, detail_label)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, back_selector, back_label), "article cache detail Back")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, detail_selector, detail_label), "article cache row focus")
    browser.keys("\ue007")
    activate('[data-action="cache-slim"]', CATALOG["storage.cache.trim"])
    snap("trim")
    activate('[data-action="cache-cancel"]', CATALOG["common.cancel"])
    assert cache_row()["sizeBytes"] == initial["sizeBytes"]
    activate('[data-action="cache-slim"]', CATALOG["storage.cache.trim"])
    activate('[data-action="cache-confirm"]', CATALOG["storage.cache.trim_action"])
    wait_for(lambda: 0 < cache_row()["sizeBytes"] < initial["sizeBytes"], "trimmed cache size")
    assert not overview()["summary"]["translations"]

    activate('[data-action="cache-clear"]', CATALOG["storage.cache.clear_analysis"])
    snap("clear")
    activate('[data-action="cache-confirm"]', CATALOG["common.clear"])
    wait_for(lambda: cache_row()["sizeBytes"] == 0, "cleared cache size")
    assert overview()["state"] == "unavailable"
    activate('[data-action="cache-rebuild"]', CATALOG["storage.cache.reanalyze"])
    activate('[data-action="cache-start-rebuild"]', CATALOG["storage.cache.reanalyze"])
    try:
        wait_prepared(1)
        cancel = CATALOG["storage.cache.cancel_analysis"]
        if is_web:
            assert browser.run("""
                const control = document.querySelector('[data-action="cache-leave-rebuild"]');
                return !control?.disabled && control?.textContent.trim() === arguments[0];
            """, cancel)
        else:
            wait_for(lambda: label_point(browser, cancel, button=True), cancel)
        snap("rebuild")
    finally:
        continue_rebuild.touch()
    wait_prepared(total)
    activate('[data-action="cache-leave-rebuild"]', CATALOG["common.done"])
    assert cache_row()["sizeBytes"] > initial["sizeBytes"]
    assert overview()["state"] == "ready"
    reusable = 0
    for sentence in range(total):
        cards = browser.engine("contextualSentenceCards", {
            "selection": selection, "reference": "en", "sentence": sentence, "schedule": False,
        })
        if cards[0]["canGenerate"]:
            assert cards[0]["state"] == "ready", cards
            reusable += 1
    assert reusable > 0
    retained = browser.engine("open", selection)
    assert retained["lesson"]["sentences"] == original["lesson"]["sentences"]
    assert retained["checkpoint"] == original["checkpoint"]

    activate('[data-action="cache-clear"]', CATALOG["storage.cache.clear_analysis"])
    activate('[data-action="cache-confirm"]', CATALOG["common.clear"])
    wait_for(lambda: cache_row()["sizeBytes"] == 0, "cleared cache before cancellation recovery")
    continue_rebuild.unlink()
    browser.run("""
        const bridge = window.__TAURI__;
        const state = window.rebuildRecovery = {armed: false, rejectedPoll: null, attempted: [], canceled: null};
        window.restoreRebuildBridge = () => { window.__TAURI__ = bridge; };
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const request = args?.request;
            if (request?.operation === 'getAnalysisRebuild' && state.armed && !state.rejectedPoll) {
                state.rejectedPoll = request.payload.taskId;
                throw {code: 'connection_lost'};
            }
            if (request?.operation === 'cancelAnalysisRebuild' && state.rejectedPoll) {
                const id = request.payload.taskId;
                state.attempted.push(id);
                if (state.attempted.length === 1) throw {code: 'connection_lost'};
                const result = await bridge.core.invoke(command, args);
                state.canceled = id;
                return result;
            }
            return bridge.core.invoke(command, args);
        }}};
    """)
    try:
        activate('[data-action="cache-rebuild"]', CATALOG["storage.cache.reanalyze"])
        activate('[data-action="cache-start-rebuild"]', CATALOG["storage.cache.reanalyze"])
        wait_prepared(1)
        ready_overview = wait_for(lambda: state if (state := overview())["state"] == "ready" else None,
                                  "committed overview before the poll failure")
        browser.run('window.rebuildRecovery.armed = true;')
        failure = CATALOG["storage.cache.rebuild_failed"]
        wait_for(lambda: browser.run('return document.body.innerText.includes(arguments[0]);', failure)
                 if is_web else label_point(browser, failure), "rebuild progress error")
        recovery = browser.run('return window.rebuildRecovery;')
        task_id = recovery["rejectedPoll"]
        assert task_id is not None and recovery["attempted"] == [task_id], recovery
        activate('[data-action="cache-leave-rebuild"]', CATALOG["storage.cache.cancel_analysis"])
        wait_for(lambda: browser.run('return window.rebuildRecovery.canceled;') == task_id,
                 "cancel retries the same known task")
        assert browser.engine("getAnalysisRebuild", {"taskId": task_id})["state"] == "unavailable"
    finally:
        browser.run('window.restoreRebuildBridge();')
        continue_rebuild.touch()

    assert overview()["summary"] == ready_overview["summary"]
    for reference in ("en", "zh-CN"):
        unfinished = browser.engine("contextualSentenceCards", {
            "selection": selection, "reference": reference, "sentence": 1, "schedule": False,
        })[0]
        assert unfinished["state"] != "ready", unfinished
    assert browser.engine("open", selection)["checkpoint"] == original["checkpoint"]
    check_article_cache_catalog(browser, frontend, snapshot_dir, widescreen_only, selection)
    print(f"{frontend} cache management: trim, clear, rebuild, and cancel after a lost progress reply", flush=True)


def check_article_cache_catalog(browser, frontend, snapshots, widescreen_only, existing):
    web = frontend == "web"
    book = current_work(browser.engine('library'), 'miyazawa-the-cat-office')
    selected = browser.engine('beginWorkPortion', {
        'trackId': 'ja-zh-CN', 'workId': book['id'], 'revision': book['revision'], 'start': 0, 'end': 2,
    })
    book_study = browser.engine('open', selected)
    units = book_study['lesson']['sentences'][0]['units']
    keys = (book_study.get('inputKeys') or [[unit['keys'] for unit in units]])[0]
    key = next(alternatives[0][0] for alternatives in keys if alternatives)
    browser.engine('input', {'selection': selected, 'sequence': book_study['checkpoint']['sequence'], 'key': key})
    checkpoints = [browser.engine('open', scope)['checkpoint'] for scope in (existing, selected)]

    def overview(scope):
        return browser.engine('overviewAnalysis', {'selection': scope, 'references': ['zh-CN', 'en']})

    wait_for(lambda: overview(selected)['state'] == 'ready', 'prepared overview in the second article cache')
    snapshot = browser.engine('getStorageOverview')
    ids = {f'article:{existing["lessonId"]}', f'article:{book["id"]}'}
    articles = [entry for entry in snapshot['entries'] if entry['id'] in ids]
    assert len(articles) == 2 and all(entry['sizeBytes'] > 0 for entry in articles), articles

    def activate(selector, label):
        if web:
            wait_for(lambda: browser.run('return !!document.querySelector(arguments[0]);', selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'nearest'});", selector)
            browser.click(selector)
        elif selector in ('[data-action="cache-slim"]', '[data-action="cache-clear"]'):
            tab_to(browser, web, selector, label, exact=True, max_steps=45)
            browser.keys('\ue007')
        else:
            flutter_click(browser, label, button=True)

    def visible(label):
        return browser.run('return document.body.innerText.includes(arguments[0]);', label) if web else label_point(browser, label)

    back_selector = '[data-action="storage-back"]'
    back = CATALOG['common.back']
    catalog_selector = '[data-action="storage-cache"]'
    catalog_label = CATALOG['storage.cache.manage_articles']
    activate('[data-action="nav-settings"]', CATALOG['nav.settings'])
    activate('[data-action="storage-overview"]', CATALOG['storage.title'])
    wait_for(lambda: visible(book['title']), 'storage inventory reloads both article caches')
    activate(catalog_selector, catalog_label)
    wait_for(lambda: visible(CATALOG['storage.cache.usage']), 'article cache list opens from storage inventory')
    sizes = [(1320, 880, 'wide')] if widescreen_only else [(1320, 880, 'wide'), (430, 920, 'portrait')]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run('return innerWidth === arguments[0];', width), 'article cache list responsive width')
        points = []
        for article in articles:
            part_names = [CATALOG[part['labelKey']] for part in article['children']]
            if web:
                point = browser.run("""
                    const control = document.querySelector(`.article-cache-card button[data-entry="${arguments[0]}"]`);
                    const card = control?.closest('article');
                    const parts = [...card?.querySelectorAll('dl > div') ?? []];
                    if (!parts.length || parts.some(part => !part.querySelector('dd').textContent.trim())) return null;
                    const rect = card.getBoundingClientRect();
                    return [rect.x, rect.y, parts.map(part => part.querySelector('dt').textContent.trim())];
                """, article['id'])
                assert point, article
                assert point[2] == part_names, point
                points.append(point[:2])
            else:
                def measured_cache_card():
                    return browser.run("""
                        const [identifier, parts] = arguments;
                        const card = [...document.querySelectorAll('[flt-semantics-identifier]')]
                            .find(node => node.getAttribute('flt-semantics-identifier') === identifier);
                        if (!card) return null;
                        const labels = [...card.querySelectorAll('flt-semantics')]
                            .map(node => (node.getAttribute('aria-label') || node.textContent).trim());
                        if (!parts.every(part => labels.some(label => label.startsWith(part + ' ')))) return null;
                        const rect = card.getBoundingClientRect();
                        return rect.width && rect.right <= innerWidth ? [rect.x, rect.y] : null;
                    """, f'article-cache-card:{article["id"]}', part_names)

                points.append(wait_for(measured_cache_card, 'accessible article cache component sizes'))
        if layout == 'wide':
            assert abs(points[0][0] - points[1][0]) > 180 and abs(points[0][1] - points[1][1]) <= 16, points
        else:
            assert abs(points[0][0] - points[1][0]) <= 4 and abs(points[0][1] - points[1][1]) > 100, points
        for label in ('storage.cache.usage', 'storage.cache.tokenization_boundaries',
                      'storage.cache.analysis_and_translations', 'storage.cache.input_plans'):
            assert visible(CATALOG[label]), label
        browser.screenshot(snapshots / f'{frontend}-all-article-cache-{layout}.png')

    browser.size(*sizes[0][:2])
    article = articles[0]
    manage = f'[data-action="storage-detail"][data-entry="{article["id"]}"]'
    manage_label = CATALOG['storage.manage_named'].format(name=article['title'])
    tab_to(browser, web, manage, manage_label, exact=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, back_selector, back, exact=True), 'article cache detail Back')
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, manage, manage_label, exact=True), 'focus restored to the original cache card')

    activate('[data-action="cache-slim"]', CATALOG['storage.cache.trim'])
    wait_for(lambda: visible(CATALOG['storage.cache.all_articles']), 'all-article trim scope')
    activate('[data-action="cache-cancel"]', CATALOG['common.cancel'])
    assert browser.engine('getStorageOverview')['categories']['articleCache'] == snapshot['categories']['articleCache']
    activate('[data-action="cache-slim"]', CATALOG['storage.cache.trim'])
    activate('[data-action="cache-confirm"]', CATALOG['storage.cache.trim_action'])
    wait_for(lambda: not visible(CATALOG['storage.cache.all_articles']), 'all-article trim closes its confirmation')
    assert all(overview(scope)['state'] == 'ready' for scope in (existing, selected))
    activate('[data-action="cache-clear"]', CATALOG['storage.cache.clear_analysis'])
    wait_for(lambda: visible(CATALOG['storage.cache.all_articles']), 'all-article clear scope')
    activate('[data-action="cache-confirm"]', CATALOG['common.clear'])
    wait_for(lambda: not visible(CATALOG['storage.cache.all_articles']), 'all-article clear closes its confirmation')
    assert all(overview(scope)['state'] == 'unavailable' for scope in (existing, selected))
    assert [browser.engine('open', scope)['checkpoint'] for scope in (existing, selected)] == checkpoints


def check_word_context(browser, frontend, snapshots, widescreen_only, fixture, alternate=False):
    web = frontend == "web"
    if alternate:
        language, title, text, surface = "en", "Moby-Dick", "Call me Ishmael.", "Call"
        note = "\u8bf4\u8bdd\u4eba\u8bf7\u8bfb\u8005\u7528\u8fd9\u4e2a\u540d\u5b57\u79f0\u547c\u4ed6\u3002"
    else:
        language, title = "ja", "I Am a Cat"
        text, surface = "\u543e\u8f29\u306f\u732b\u3067\u3042\u308b\u3002", "\u543e\u8f29"
        note = "\u732b\u7528\u8fd9\u4e2a\u7b2c\u4e00\u4eba\u79f0\u81ea\u79f0\u3002"
    selection = browser.engine("importArticle", {
        "requestId": "word-context-note", "language": language, "title": title,
        "source": {"kind": "text", "text": text},
    })["selection"]
    lesson = browser.engine("open", selection)["lesson"]
    assert [line["text"] for line in lesson["sentences"]] == [text]
    units = lesson["sentences"][0]["units"]
    request = {"selection": selection, "reference": "zh-CN", "sentence": 0}
    word = browser.engine("contextualSentenceCards", request)[0]["words"][0]
    assert word["unit"] == 0 and word["surface"] == surface, word
    base = word["senses"][0]
    sense = base
    if alternate:
        assert base["source"] == "ecdict" and base["entry"] == "call:1", base
        sense = next(row for row in word["senses"] if row["entry"] == "call:2")
    identity = {key: sense[key] for key in ("source", "entry")}
    fixture.joinpath("word.json").write_text(json.dumps({"identity": identity, "note": note}), encoding="utf-8")

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0] + ':not(:disabled)');", selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def shows_note(selector):
        if web:
            return browser.run("""
                const block = document.querySelector(arguments[0]);
                return block && [...block.querySelectorAll('.contextual-note p')]
                    .some(node => node.textContent === arguments[1]);
            """, selector, note)
        note_point = label_point(browser, note)
        if selector == '.review-word-detail':
            return note_point and label_point(browser, CATALOG["favorites.edit_note"], button=True)
        return note_point and (label_point(browser, CHINESE["focus"], button=True)
                               or label_point(browser, CATALOG["draft.type"], button=True))

    def shown_base():
        if web:
            return browser.run("""
                return [...document.querySelectorAll('.words .sense-list li')]
                    .some(node => node.dataset.source === arguments[0] && node.dataset.entry === arguments[1]);
            """, base["source"], base["entry"])
        return label_point(browser, base["gloss"])

    def checkpoint():
        return browser.engine("open", selection)["checkpoint"]

    def scroll_portrait(amount):
        browser.run("""
            const y = Math.round(innerHeight * .67);
            document.elementFromPoint(12, y)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, cancelable: true, clientX: 12, clientY: y, deltaY: arguments[0],
            }));
        """, amount)
        time.sleep(.35)

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    if alternate:
        if web:
            choose_web_language(browser, "#learning-select", "en")
        else:
            flutter_click(browser, CHINESE["japanese"], button=True)
            flutter_click(browser, CHINESE["english"], button=True)
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    saved = checkpoint()
    assert saved["sentence"] == 0 and saved["unit"] == 0
    wait_for(lambda: shown_base() and not shows_note('.words'), "base definition before the provider returns")

    def detail_gloss(text):
        if web:
            return browser.run("""
                const card = document.querySelector('.review-word-detail > .card');
                return !!card && [...card.querySelectorAll(':scope > p')].some(node => node.textContent === arguments[0]);
            """, text)
        return label_point(browser, CATALOG["favorites.edit_note"], button=True) and label_point(browser, text)

    if alternate:
        wait_for(lambda: browser.engine("contextualSentenceCards", request)[0]["state"] == "pending",
                 "Study has started the contextual analysis")
        click('[data-action="review-current-word"]', CATALOG["practice.view_word"])
        wait_for(lambda: detail_gloss(base["gloss"]), "original sense opens before the model result")
    fixture.joinpath("release-word").touch()

    def fresh_word():
        row = browser.engine("contextualSentenceCards", request)[0]
        return row["words"][0] if row["state"] == "ready" else None

    validated = wait_for(fresh_word, "validated contextual note")
    assert validated["note"] == note and validated["selected"] == identity, validated
    assert validated["senses"] == word["senses"]

    if alternate:
        assert detail_gloss(base["gloss"]) and not shows_note('.review-word-detail')
        click('[data-action="review-word-back"]', CATALOG["common.back"])
        browser.run("""
            const bridge = window.__TAURI__;
            const core = bridge.core;
            window.__TAURI__ = {...bridge, core: {...core, invoke(command, args) {
                const result = core.invoke(command, args);
                const request = args?.request;
                if (!window.holdWordNote || request?.operation !== 'contextualSentenceCards' ||
                    request.payload.schedule !== false) return result;
                return result.then(reply => new Promise(resolve => {
                    window.releaseWordNote = () => resolve(reply);
                }));
            }}};
        """)

    screenshots = "contextual-sense" if alternate else "word-note"
    for width, height, layout in [(1320, 880, "wide"), (430, 920, "portrait")]:
        if layout == "portrait" and widescreen_only:
            break
        browser.size(width, height)
        wait_for(lambda: browser.run('return innerWidth === arguments[0];', width), "word note viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        if layout == "portrait":
            time.sleep(.35)
            click('[data-action="tab-word"]', CATALOG["practice.word_tab"])
        wait_for(lambda: shows_note('.words'), "contextual note in Standard Study")
        if alternate:
            verb = CATALOG["review.classification.verb"]
            if web:
                assert browser.run("return document.querySelector('.words .contextual-note').textContent.includes(arguments[0]);", verb)
            else:
                assert label_point(browser, verb)
            browser.pointer(4, 380)
            time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{screenshots}-study-{layout}.png")
        if not web and layout == "portrait":
            scroll_portrait(460)
        if alternate:
            browser.run("window.holdWordNote = true;")
        click('[data-action="review-current-word"]', CATALOG["practice.view_word"])
        if alternate:
            wait_for(lambda: browser.run("return !!window.releaseWordNote;"), "detail refresh held at the bridge")
        wait_for(lambda: shows_note('.review-word-detail') and detail_gloss(sense["gloss"]),
                 "same contextual note and exact sense in Word Detail")
        if alternate:
            browser.run("window.holdWordNote = false; window.releaseWordNote(); delete window.releaseWordNote;")
            if layout == "wide":
                favorite = CATALOG["a11y.favorite_word"].format(word=sense["headword"])
                if web:
                    click('[data-action="personal-word-favorite"]', favorite)
                else:
                    flutter_click(browser, favorite)
                items = wait_for(lambda: browser.engine("listSavedItems", {"filter": "word"})["items"], "saved contextual sense")
                assert items[0]["snapshot"]["dictionary"]["sense"] == identity, items
                assert items[0]["snapshot"]["gloss"] == sense["gloss"], items
            if web:
                browser.run("window.scrollTo(0, 0);")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{screenshots}-detail-{layout}.png")
        click('[data-action="review-word-back"]', CATALOG["common.back"])
        if not web and layout == "portrait":
            scroll_portrait(-420)
        wait_for(lambda: shows_note('.words'), "return to the same word note")
        assert_practice_position(saved, checkpoint(), 0)
    if not widescreen_only:
        click('[data-action="type"]', CATALOG["draft.type"])
    browser.keys(units[0]["keys"][0])
    wait_for(lambda: checkpoint()["unit"] != 0 and not shows_note('.words'), "word note leaves with the old word")
    print(f"{frontend}: validated contextual word note appears in Study and Word Detail and follows the original word", flush=True)


def check_review_context(browser, frontend, snapshots, widescreen_only, fixture):
    web = frontend == "web"
    title = "I Am a Cat"
    source = CHINESE["cat"] + "\u3002\u540d\u524d\u306f\u307e\u3060\u7121\u3044\u3002"
    article = browser.engine("importArticle", {
        "requestId": "review-context", "language": "ja", "title": title,
        "source": {"kind": "text", "text": source},
    })
    selection = {**article["selection"], "trackId": "ja-zh-CN"}
    lesson = browser.engine("open", selection)["lesson"]
    lines = [line["text"] for line in lesson["sentences"]]
    assert "".join(lines) == source
    sequence = 0
    for index, line in enumerate(lesson["sentences"]):
        for unit in line["units"]:
            if not unit["keys"]:
                continue
            if index == 1 and unit["text"] == "\u306f":
                rejected = browser.engine("input", {"selection": selection, "sequence": sequence, "key": "x"})
                assert rejected["rejected"]
                sequence = rejected["checkpoint"]["sequence"]
            for key in unit["keys"][0]:
                progress = browser.engine("input", {"selection": selection, "sequence": sequence, "key": key})
                assert not progress["rejected"]
                sequence = progress["checkpoint"]["sequence"]
    checkpoint = browser.engine("open", selection)["checkpoint"]
    assert checkpoint["complete"]
    assert checkpoint["mistyped"] == [[1, 1]]
    scope = {"articleId": article["articleId"], "tier": "clear"}
    estimate = browser.engine("estimateAnalysisCleanup", scope)
    browser.engine("trimArticleAnalysis", {
        **scope, "expectedGeneration": estimate["generation"], "mutationId": "review-context-clear",
    })
    headword = "\u543e\u8f29"
    word = next(row for row in browser.engine("reviewVocabulary", selection)
                if row["sense"]["headword"] == headword and row["occurrences"][0][0] == 0)
    fixture.joinpath("word.json").write_text(json.dumps({
        key: word["sense"][key] for key in ("source", "entry")
    }), encoding="utf-8")

    def cards(index):
        return browser.engine("contextualSentenceCards", {
            "selection": selection, "reference": "zh-CN", "sentence": index,
        })[0]

    def capture(view, portrait=(390, 740)):
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-review-context-{view}-wide.png")
        if not widescreen_only:
            browser.size(*portrait)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait review analysis")
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-review-context-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "wide review analysis")

    def click(selector, title, button=True):
        if web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector(arguments[0]);
                return control?.getClientRects().length && !control.disabled;
            """, selector), title)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'nearest'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, title, button=button)

    def shown(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def resize_review(width, height):
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];",
                                     width, height), "review viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
            wait_for(lambda: browser.run("return document.hasFocus();"), "keyboard focus after resizing review")

    pane_action = '[data-study-focus="review-pane-source"]'
    pane_label = CATALOG["review.view_article"]

    def highlighted_preview(sentence, anchor):
        line = lesson["sentences"][sentence]
        start, end = anchor
        span = "".join(unit["text"] for unit in line["units"][start:end])
        if web:
            wait_for(lambda: browser.run("""
                const [sentence, span, start, end, text] = arguments;
                const pane = document.querySelector('.review-source-pane');
                const action = pane?.querySelector('[data-action="review-occurrence"]');
                return pane?.querySelector('p')?.textContent === text &&
                    pane.querySelector('mark')?.textContent === span &&
                    Number(action.dataset.sentence) === sentence &&
                    Number(action.dataset.start) === start && Number(action.dataset.end) === end;
            """, sentence, span, start, end, line["text"]), "review pane emphasizes the selected source range")
        else:
            wait_for(lambda: (preview := label_point(browser, line["text"])) and preview[0] > 720,
                     "selected source sentence in the Flutter review pane")
        return span

    def return_to_portrait_row(selector, label, sentence, anchor, view, gloss=None):
        span = highlighted_preview(sentence, anchor)
        tab_to(browser, web, pane_action, pane_label)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', lines[sentence]),
                 "preview opens its exact keyboard source")
        if web:
            assert browser.run("return document.querySelector('.review-active-sentence strong')?.textContent;") == span
        resize_review(430, 920)
        back_label = CATALOG["common.back"]
        tab_to(browser, web, '[data-action="review-occurrence-back"]', back_label, reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, selector, label)
                 and 0 < focused_top(browser) < 850, "Back reveals and focuses the same review row in portrait")
        if not web and gloss:
            wait_for(lambda: (row := label_point(browser, gloss)) and abs(row[1] - focused_top(browser) - 18) <= 30,
                     "focus returns to the selected sense among identical headwords")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-review-context-{view}-portrait.png")
        resize_review(1320, 880)
        highlighted_preview(sentence, anchor)

    sentence_filter_labels = {"all": CATALOG["common.all"], 0: CATALOG["review.first_sentence"], 1: CATALOG["review.second_sentence"]}

    def select_sentence(value):
        selector = f'[data-action="review-sentence-filter"][data-sentence="{value}"]'
        label = sentence_filter_labels[value]
        if not web and value == "all":
            assert browser.run("""
                const chip = [...document.querySelectorAll('flt-semantics[aria-checked]')].find(node =>
                    !node.querySelector('flt-semantics') && (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0]);
                chip?.focus();
                return !!chip;
            """, label), "focus the All sentence chip beside the curriculum picker"
        else:
            tab_to(browser, web, selector, label, exact=True, max_steps=36)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, selector, label, exact=True), "keep focus on the selected sentence button")
        if web:
            wait_for(lambda: browser.run("return document.querySelector(arguments[0])?.getAttribute('aria-pressed') === 'true';", selector),
                     "sentence filter exposes its selected state")
        else:
            wait_for(lambda: browser.run("""
                let target = document.activeElement;
                while (target?.shadowRoot?.activeElement) target = target.shadowRoot.activeElement;
                return target?.getAttribute('aria-checked') === 'true';
            """), "sentence chip exposes its selected state")

    action = '[data-contextual-review] [data-action="retry-contextual"]'
    prepare = CATALOG["analysis.generate_context"]
    retry = CATALOG["analysis.retry_context"]
    preparing = CATALOG["analysis.preparing_context"]
    note = "\u8fd9\u91cc\u7528\u4e3b\u9898\u52a9\u8bcd\u5f15\u51fa\u53d9\u8ff0\u5bf9\u8c61\u3002"
    duplicate_form = "\u4fc2\u52a9\u8a5e\u300c\u306f\u300d"
    duplicate_point = len(lesson["sentences"][1]["grammar"])
    original_form = lesson["sentences"][1]["grammar"][0]["form"]
    curriculum = next((level for point in lesson["sentences"][1]["grammar"] for level in point.get("levelAssignments", [])
                       if level["scheme"] == "curriculum"), None)
    curriculum_key = [curriculum[key] for key in ("source", "revision", "levelId", "status")] if curriculum else None
    browser.run("""
        const [lesson, form, level] = arguments;
        const key = item => JSON.stringify([item.source, item.revision, item.levelId, item.status]);
        const bridge = window.__TAURI__;
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const result = await bridge.core.invoke(command, args);
            if (['open', 'resumePractice'].includes(args?.request?.operation) &&
                result?.lesson?.id === lesson) {
                const grammar = result.lesson.sentences[1].grammar;
                if (grammar.length) grammar.push({...grammar[0], form, constructionId: 'fixture-same-span'});
                if (level && window.typologueSentenceFilters) for (const point of result.lesson.sentences[0].grammar) {
                    point.levelAssignments = point.levelAssignments?.filter(item => key(item) !== JSON.stringify(level));
                }
            }
            return result;
        }}};
    """, selection["lessonId"], duplicate_form, curriculum_key)
    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
    wait_for(lambda: shown(CATALOG["review.first_sentence"]) and shown(CATALOG["review.second_sentence"]), "direct sentence filters")
    first_line = lesson["sentences"][0]
    copula = next(index for index, grammar in enumerate(first_line["grammar"]) if grammar["form"] == "\u3067\u3042\u308b")
    copula_row = f'[data-action="review-select-context"][data-sentence="0"][data-point="{copula}"]'
    copula_label = CATALOG["review.grammar_source"].format(form=first_line["grammar"][copula]["form"], sentence=lines[0])

    def choose_curriculum(enabled):
        if web:
            value = json.dumps(curriculum_key, separators=(",", ":")) if enabled else ""
            assert browser.run("""
                const picker = document.querySelector('#review-level-grammar-curriculum');
                picker.value = arguments[0];
                if (picker.value !== arguments[0]) return false;
                picker.dispatchEvent(new Event('change', {bubbles: true}));
                return true;
            """, value)
        else:
            caption = CATALOG["review.classification.curriculum"]
            x, y = wait_for(lambda: label_point(browser, caption), "curriculum selector")
            browser.pointer(x, y + 29)
            time.sleep(.25)
            option = curriculum["label"].get("zh-CN", curriculum["label"]["en"]) if enabled else CATALOG["common.all"]
            x, y = wait_for(lambda: browser.run("""
                const item = [...document.querySelectorAll('flt-semantics[role="menuitem"]')].find(node =>
                    (node.getAttribute('aria-label') || node.textContent).trim().startsWith(arguments[0]));
                const bounds = item?.getBoundingClientRect();
                return bounds?.width ? [Math.round(bounds.x + bounds.width / 2), Math.round(bounds.y + bounds.height / 2)] : null;
            """, option), "curriculum menu option")
            browser.pointer(x, y)
            wait_for(lambda: browser.run("return !document.querySelector('flt-semantics[role=menuitem]');"),
                     "curriculum menu closes after selecting its option")

    def check_sentence_filter_layout(layout):
        labels = [CATALOG["review.grammar_source"].format(form=line["grammar"][0]["form"], sentence=line["text"])
                  for line in lesson["sentences"]]

        def only(sentence):
            if web:
                return browser.run("""
                    const rows = [...document.querySelectorAll('.review-grammar-anchor')];
                    return rows.length > 0 && rows.every(row => Number(row.dataset.sentence) === arguments[0]);
                """, sentence)
            return label_point(browser, labels[sentence], True) and not label_point(browser, labels[1 - sentence], True)

        for sentence in range(2):
            select_sentence(sentence)
            wait_for(lambda: only(sentence), "only the chosen sentence's grammar occurrences are available")
            if layout == "wide":
                highlighted_preview(sentence, lesson["sentences"][sentence]["grammar"][0]["anchor"])
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-review-grammar-sentence-filter-{layout}.png")
        if curriculum:
            choose_curriculum(enabled=True)
            select_sentence(0)
            wait_for(lambda: shown(CATALOG["review.no_matching_grammar"]), "no grammar matches the combined filters")
            assert shown(CATALOG["review.second_sentence"]) and shown(CATALOG["review.classification.curriculum"])
            select_sentence("all")
            wait_for(lambda: only(1), "All clears the sentence filter and preserves the chosen curriculum level")
            select_sentence(1)
            wait_for(lambda: only(1) and not shown(CATALOG["review.no_matching_grammar"]), "changing the sentence restores matching grammar")
            choose_curriculum(enabled=False)
        select_sentence("all")
        wait_for(lambda: shown(lines[0]), "All restores the unfiltered grammar list")

    highlighted_preview(0, first_line["grammar"][0]["anchor"])
    tab_to(browser, web, copula_row, copula_label)
    browser.keys("\ue007")
    copula_span = highlighted_preview(0, first_line["grammar"][copula]["anchor"])
    if web:
        assert browser.run("return document.querySelector(arguments[0])?.querySelector('mark')?.textContent;", copula_row) == copula_span
    time.sleep(.25)
    browser.screenshot(snapshots / f"{frontend}-review-context-grammar-highlight-wide.png")
    if not widescreen_only:
        return_to_portrait_row(copula_row, copula_label, 0, first_line["grammar"][copula]["anchor"], "grammar-highlight")
    if web:
        select_sentence(1)
    else:
        flutter_click(browser, sentence_filter_labels[1])
    wait_for(lambda: shown(prepare), "prepare selected grammar sentence")
    assert [cards(index)["state"] for index in range(2)] == ["unavailable", "unavailable"]
    repeat = f'[data-action="review-select-context"][data-sentence="1"][data-point="{duplicate_point}"]'
    repeat_label = CATALOG["review.grammar_source"].format(form=duplicate_form, sentence=lines[1])
    locate = f'[data-action="review-locate-context"][data-sentence="1"][data-point="{duplicate_point}"]'
    locate_label = CATALOG["review.grammar_locate_source"].format(form=duplicate_form, sentence=lines[1])
    first = '[data-action="review-select-context"][data-sentence="1"][data-point="0"]'
    first_label = CATALOG["review.grammar_source"].format(form=original_form, sentence=lines[1])

    def select_grammar_example(selector, label, *, reverse=False):
        tab_to(browser, web, selector, label, reverse=reverse, exact=True, max_steps=36)
        browser.keys("\ue007")

    def duplicate_selected():
        if web:
            return browser.run("""
            const row = document.querySelector(arguments[0]);
            return row?.getAttribute('aria-current') === 'true' &&
                    !!row.closest('.review-grammar-occurrence').querySelector('[data-contextual-review]');
            """, repeat)
        return browser.run("""
            const buttons = [...document.querySelectorAll('flt-semantics[role="button"]')];
            const named = label => buttons.find(node =>
                (node.getAttribute('aria-label') || node.textContent).trim() === label);
            const example = named(arguments[0]);
            const action = named(arguments[1])?.getBoundingClientRect();
            return !!example?.closest('[aria-current="true"]') &&
                action?.width > 0 && action.top > example.getBoundingClientRect().bottom;
        """, repeat_label, prepare)

    def check_locate_arrow(layout, resize_to=None):
        tab_to(browser, web, locate, locate_label, exact=True, max_steps=36)
        time.sleep(.25)
        top = focused_top(browser)
        if web:
            assert browser.run("""
                const example = document.querySelector(arguments[0]).getBoundingClientRect();
                const arrow = document.querySelector(arguments[1]).getBoundingClientRect();
                return example.right <= arrow.left && Math.abs((example.top + example.bottom - arrow.top - arrow.bottom) / 2) <= 2;
            """, repeat, locate), "the locate arrow sits next to its grammar example"
        else:
            arrow = label_point(browser, locate_label, True)
            example = label_point(browser, repeat_label, True)
            assert arrow and example and arrow[0] > example[0] and abs(arrow[1] - example[1]) <= 3, (arrow, example)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', lines[1]),
                 "locate arrow opens and focuses its original sentence")
        if web:
            start, end = lesson["sentences"][1]["grammar"][0]["anchor"]
            span = "".join(unit["text"] for unit in lesson["sentences"][1]["units"][start:end])
            assert browser.run("return document.querySelector('.review-active-sentence strong')?.textContent;") == span
        if resize_to:
            resize_review(*resize_to)
        back_label = CATALOG["common.back"]
        tab_to(browser, web, '[data-action="review-occurrence-back"]', back_label, reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, locate, locate_label, exact=True), "Back focuses the same locate arrow")
        if web and not resize_to:
            wait_for(lambda: abs(focused_top(browser) - top) <= 3, f"restore the original arrow near {top}px")
        else:
            assert 40 <= focused_top(browser) < browser.run("return innerHeight;") - 48
        wait_for(duplicate_selected, "the locate arrow preserves the selected grammar entry")
        if not resize_to:
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-review-grammar-locate-{layout}.png")

    def persisted_note():
        if web:
            return browser.run("""
                return document.querySelector('[data-contextual-grammar="1:0"] .contextual-note p')?.textContent === arguments[0]
                    && !document.querySelector('[data-contextual-grammar="0:0"] .contextual-note p');
            """, note)
        return shown(note)

    select_grammar_example(repeat, repeat_label)
    wait_for(duplicate_selected, "analysis action follows the chosen grammar entry with the same span")
    check_locate_arrow("wide")
    select_grammar_example(first, first_label, reverse=True)
    if not widescreen_only:
        check_locate_arrow("wide", resize_to=(430, 920))
        check_locate_arrow("portrait")
        tab_to(browser, web, repeat, repeat_label, reverse=True)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', lines[1]),
                 "the selected construction opens its original sentence in portrait")
        tab_to(browser, web, '[data-action="review-occurrence-back"]', CATALOG['common.back'], reverse=True)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, repeat, repeat_label), "return to the exact construction")
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "wide grammar review with the same selection")
        wait_for(duplicate_selected, "analysis action stays with the chosen construction after returning")
        select_grammar_example(first, first_label, reverse=True)
    capture("grammar-before")
    click(action, prepare)
    wait_for(lambda: shown(retry), "failed analysis and available retry")
    assert cards(1)["state"] == "failed"
    assert cards(0)["state"] == "unavailable"
    click(action, retry)
    wait_for(lambda: shown(preparing), "pending grammar analysis")
    select_sentence("all")
    first_source = '[data-action="review-select-context"][data-sentence="0"][data-point="0"]'
    first_source_label = CATALOG["review.grammar_source"].format(
        form=lesson["sentences"][0]["grammar"][0]["form"], sentence=lines[0])
    click(first_source, first_source_label)
    wait_for(lambda: shown(prepare), "select the first sentence while the second is pending")
    fixture.joinpath("release-grammar").touch()
    wait_for(lambda: persisted_note() and shown(prepare) and cards(1)["state"] == "ready",
             "the result appears at its original grammar point after selection moves")
    assert cards(0)["state"] == "unavailable"
    capture("grammar-ready")

    click('[data-action="review-back"]', CATALOG["draft.back_to_library"])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    browser.run("""
        const [selection, note] = arguments;
        const bridge = window.__TAURI__;
        const gate = window.typologueGrammarRead = {bridge, batches: [], recovered: false};
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const {operation, payload} = args?.request ?? {};
            if (operation !== 'reviewGrammarNotes' || payload.reference !== 'zh-CN' ||
                payload.selection.lessonId !== selection.lessonId || payload.selection.revision !== selection.revision) {
                return bridge.core.invoke(command, args);
            }
            gate.batches.push(payload.sentences);
            if (gate.batches.length === 1) throw {code: 'connection_lost', retryable: true};
            const rows = await bridge.core.invoke(command, args);
            gate.recovered ||= rows.some(row => row.index === 1 && row.notes.some(entry => entry.point === 0 && entry.note === note));
            return rows;
        }}};
    """, selection, note)
    try:
        click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
        wait_for(lambda: browser.run("return typologueGrammarRead.recovered;") and persisted_note() and shown(prepare),
                 "reopened grammar review recovers a saved note after one transport failure")
        assert browser.run("return typologueGrammarRead.batches.slice(0, 2);") == [[0, 1], [0, 1]]
        assert [json.loads(line) for line in fixture.joinpath("requests.jsonl").read_text().splitlines()] == [lines[1], lines[1]]
        capture("grammar-recovered", portrait=(430, 920))
    finally:
        browser.run("window.__TAURI__ = typologueGrammarRead.bridge; delete window.typologueGrammarRead;")
    assert cards(0)["state"] == "unavailable"

    click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
    word_detail = CATALOG["a11y.view_item"].format(item=headword)
    click(f'[data-action="review-word-detail"][data-word-id="{word["id"]}"]', word_detail)
    wait_for(lambda: shown(prepare), "prepare the word's exact source sentence")
    capture("word-before")
    click(action, prepare)
    wait_for(lambda: shown(preparing), "pending Word Detail analysis")
    click('[data-action="review-word-back"]', CATALOG["common.back"])
    click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
    wait_for(lambda: persisted_note() and shown(preparing), "ready grammar remains next to the pending sentence")
    assert cards(0)["state"] == "pending"
    capture("grammar-retained", portrait=(430, 920))
    click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
    click(f'[data-action="review-word-detail"][data-word-id="{word["id"]}"]', word_detail)
    fixture.joinpath("release-word").touch()
    wait_for(lambda: shown(CATALOG["analysis.local_sense"]) and cards(0)["state"] == "ready", "selected contextual word sense")
    capture("word-ready")
    occurrence = '.review-occurrences [data-action="review-occurrence"]'
    tab_to(browser, web, occurrence, lines[0])
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', lines[0]),
             'word occurrence focuses its original sentence')
    check_original_sentence_layout(browser, web)
    if web:
        assert browser.run("return document.querySelector('.review-active-sentence strong')?.textContent;") == headword
    tab_to(browser, web, '[data-action="review-occurrence-back"]', CATALOG['common.back'], reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, occurrence, lines[0]), 'focus restored to the occurrence in Word Detail')

    click('[data-action="review-word-back"]', CATALOG["common.back"])
    click('[data-action="review-word-filter"][data-filter="mistyped"]', CATALOG["review.mistyped_words"])
    repeated = next(row for row in browser.engine("reviewVocabulary", selection)
                    if row["sense"]["headword"] == "\u306f" and row["occurrences"] == [[0, 1], [1, 1]])
    if web:
        wait_for(lambda: browser.run("""
            return document.querySelector('.review-source-pane p')?.textContent === arguments[0];
        """, lines[1]), "word review shows the actual mistyped occurrence")
    else:
        wait_for(lambda: shown(lines[1]) and not shown(lines[0]), "word review shows the actual mistyped occurrence")
    highlighted_preview(1, [1, 2])
    time.sleep(.25)
    browser.screenshot(snapshots / f"{frontend}-review-context-word-highlight-wide.png")
    if not widescreen_only:
        word_row = f'[data-action="review-word-detail"][data-word-id="{repeated["id"]}"]'
        word_label = CATALOG["a11y.view_item"].format(item=repeated["sense"]["headword"])
        return_to_portrait_row(word_row, word_label, 1, [1, 2], "word-highlight", gloss=repeated["sense"]["gloss"])
    detail_action = f'[data-action="review-word-detail"][data-word-id="{repeated["id"]}"]'
    detail_label = CATALOG["a11y.view_item"].format(item="\u306f")
    detail_back = '[data-action="review-word-back"]'
    back_label = CATALOG["common.back"]
    tab_to(browser, web, detail_action, detail_label)
    detail_offset = focused_top(browser)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, detail_back, back_label), "focus Back in Word Detail")
    if web:
        wait_for(lambda: browser.run("""
            const occurrences = [...document.querySelectorAll('.review-occurrences button')];
            const actions = document.querySelector('.review-word-actions');
            return actions && occurrences.length === 2 &&
                !!(actions.compareDocumentPosition(occurrences[0]) & Node.DOCUMENT_POSITION_FOLLOWING) &&
                occurrences.every((row, index) => row.querySelector('.review-occurrence-title').textContent === arguments[0] &&
                    row.querySelector('.review-occurrence-text').textContent === arguments[1][index] &&
                    row.querySelector('mark')?.textContent === arguments[2]);
        """, title, list(reversed(lines)), "\u306f"), "word details identify both exact sources with the mistyped one first")
    else:
        wait_for(lambda: (mistyped := label_point(browser, lines[1], True)) and
                 (other := label_point(browser, lines[0], True)) and
                 (credited := label_point(browser, title + "\n" + lines[1], True)) and credited == mistyped and
                 (favorite := label_point(browser, CATALOG["favorites.save"])) and favorite[1] < mistyped[1] < other[1],
                 "word details identify both exact sources with the mistyped one first")
    capture("word-sources")
    faulty = '[data-study-focus="review-word-source:1:1"]'
    tab_to(browser, web, faulty, lines[1])
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', lines[1]),
             "the actual mistyped sentence receives keyboard focus")
    capture("mistyped-source")
    tab_to(browser, web, '[data-action="review-occurrence-back"]', CATALOG['common.back'], reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, faulty, lines[1]), "return to the mistyped occurrence")
    tab_to(browser, web, detail_back, back_label, reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, detail_action, detail_label)
             and abs(focused_top(browser) - detail_offset) <= 2, "return to the exact filtered word and scroll")
    if not widescreen_only:
        browser.size(430, 920)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait vocabulary review")
        if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
            focus_x11_window(430, 920)
            wait_for(lambda: browser.run('return document.hasFocus();'), 'keyboard focus in the resized vocabulary review')
        tab_to(browser, web, detail_action, detail_label)
        detail_offset = focused_top(browser)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, detail_back, back_label), "focus Back in portrait Word Detail")
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, detail_action, detail_label)
                 and abs(focused_top(browser) - detail_offset) <= 2, "return to the exact word in portrait")
    assert any(point.get("note") == note for point in cards(1)["grammar"])
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    trace = [json.loads(line) for line in fixture.joinpath("requests.jsonl").read_text().splitlines()]
    assert trace == [lines[1], lines[1], lines[0]], trace
    resize_review(1320, 880)
    tab_to(browser, web, '[data-action="review-back"]', CATALOG["draft.back_to_library"], reverse=True, max_steps=36)
    browser.keys("\ue007")
    browser.run("window.typologueSentenceFilters = true;")
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
    check_sentence_filter_layout("wide")
    if not widescreen_only:
        resize_review(430, 920)
        check_sentence_filter_layout("portrait")
    assert browser.engine("open", selection)["checkpoint"] == checkpoint

    resize_review(1320, 880)
    click('[data-action="review-back"]', CATALOG["draft.back_to_library"])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    browser.run("""
        const lesson = arguments[0];
        const bridge = window.__TAURI__;
        const gate = window.typologueGrammarScope = {bridge};
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const {operation, payload} = args?.request ?? {};
            const rows = await bridge.core.invoke(command, args);
            if (operation !== 'reviewGrammarNotes' || payload.selection.lessonId !== lesson) return rows;
            if (payload.reference === 'zh-CN' && !gate.release) {
                gate.chinese = rows;
                return new Promise(resolve => gate.release = () => {
                    resolve(rows);
                    requestAnimationFrame(() => requestAnimationFrame(() => gate.released = true));
                });
            }
            if (payload.reference === 'en') gate.english = rows;
            return rows;
        }}};
    """, selection["lessonId"])
    try:
        click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
        wait_for(lambda: browser.run("return !!typologueGrammarScope.release;"), "hold the saved Chinese note at the bridge")
        assert browser.run("""
            return typologueGrammarScope.chinese.some(row => row.index === 1 && row.notes.some(entry => entry.note === arguments[0]));
        """, note)
        assert not shown(note)
        settings = browser.engine("getStudyPreferences", {"language": "ja"})
        browser.engine("updateStudyPreferences", {"scope": "ja", "expectedVersion": settings["version"],
                      "changes": {"referenceLanguages": ["en"]}})
        click('[data-action="review-back"]', CATALOG["draft.back_to_library"])
        wait_for(lambda: browser.run("""
            return JSON.stringify(JSON.parse(localStorage.getItem('study-preferences-v1')).profiles.ja) === '["en"]';
        """), "load English as the Japanese reference language")
        click(f'[data-lesson="{selection["lessonId"]}"]', title)
        click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
        wait_for(lambda: browser.run("return !!typologueGrammarScope.english;") and shown(prepare),
                 "read the English grammar cache in the new review")
        assert browser.run("return typologueGrammarScope.english;") == []
        browser.run("typologueGrammarScope.release();")
        wait_for(lambda: browser.run("return typologueGrammarScope.released;"), "deliver the earlier reference reply")
        assert shown(prepare) and not shown(note)
    finally:
        browser.run("typologueGrammarScope.release?.(); window.__TAURI__ = typologueGrammarScope.bridge; delete window.typologueGrammarScope;")
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    assert [json.loads(line) for line in fixture.joinpath("requests.jsonl").read_text().splitlines()] == trace
    print(f"{frontend} review analysis: read recovery, reference scope, sentence and level filters, exact sources, and keyboard return", flush=True)


def check_unresolved_review(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "Moby-Dick"
    line = "Call me Ishmael."
    name = "Ishmael"
    selection = browser.engine("importArticle", {
        "requestId": "review-unresolved", "language": "en", "title": title,
        "source": {"kind": "text", "text": f"{line} {line}"},
    })["selection"]
    initial = browser.engine("open", selection)["checkpoint"]
    for sequence, key in enumerate("Call me IshmaelCall me xIshmael", initial["sequence"]):
        result = browser.engine("input", {"selection": selection, "sequence": sequence, "key": key})
        assert result["rejected"] == (key == "x"), (sequence, key, result)
    checkpoint = result["checkpoint"]
    assert checkpoint["complete"] and checkpoint["mistyped"] == [[1, 4]]
    word = next(row for row in browser.engine("reviewVocabulary", selection) if row["sense"]["headword"] == name)
    assert word["occurrences"] == [[0, 4], [1, 4]] and word["sense"]["source"] == ""
    other_title = "Moby-Dick, Chapter 1"
    other = browser.engine("importArticle", {
        "requestId": "elements-unresolved", "language": "en", "title": other_title,
        "source": {"kind": "text", "text": " ".join([line] * 3)},
    })["selection"]
    partial = browser.engine("input", {"selection": other, "sequence": 0, "key": "C"})["checkpoint"]

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), f"show {label}")
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def shown(text):
        return browser.run("return document.body.innerText.includes(arguments[0]);", text) if web else label_point(browser, text)

    click('[data-action="nav-practice"]', CHINESE["practice"])
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"])
        flutter_click(browser, CHINESE["english"])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])

    detail = f'[data-action="review-word-detail"][data-word-id="{word["id"]}"]'
    detail_label = CATALOG["a11y.view_item"].format(item=name)
    detail_back = '[data-action="review-word-back"]'
    back_label = CATALOG["common.back"]
    missing = CATALOG["review.no_definition"]
    elements = CATALOG["review.language_elements"]

    def check_elements(layout):
        click('[data-action="personal-elements"]', elements)
        choice = '[data-personal="choose"][data-index="{}"]'

        def listed(scope):
            return browser.engine("listArticleElements", {"selection": selection, "kind": "word", "scope": scope})["choices"]

        def choose(index, label):
            selector = choice.format(index)
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector)
                     if web else label_point(browser, name, True), "load unresolved Language Elements")
            tab_to(browser, web, selector, label, max_steps=48)
            browser.keys("\ue007")

        rows = listed("article")
        index = next(index for index, row in enumerate(rows) if row["label"] == name)
        choose(index, name)
        wait_for(lambda: browser.run("return document.querySelector('.personal-card h2')?.textContent === arguments[0];", name)
                 if web else label_point(browser, name) and shown(CATALOG["review.source_articles"]),
                 "unresolved article element loads its source links")
        personal_source_keys(browser, web, '[data-personal="source"]', title, line)
        click('[data-personal="scope"][data-scope="studied"]', CATALOG["favorites.studied_articles"])
        rows = listed("studied")
        same_form = [(index, row) for index, row in enumerate(rows) if row["label"] == name]
        assert {row["articleTitle"] for _, row in same_form} == {title, other_title}, same_form
        index, row = next((index, row) for index, row in same_form if row["articleTitle"] == other_title)
        revision = CATALOG["history.archive.revision"].replace("{revision, number}", str(other["revision"]))
        choose(index, f"{name}\n{missing}\n{other_title} \u00b7 {revision}")
        wait_for(lambda: browser.run("""
            return document.querySelector('.personal-card h2')?.textContent === arguments[0] &&
                document.querySelector('[data-personal=source] strong')?.textContent === arguments[1];
        """, name, other_title)
                 if web else label_point(browser, f"{other_title}\n{line}", True), "choose the separate studied article occurrence")
        if web and layout == "portrait":
            assert browser.run("""
                const list = document.querySelector('.personal-list-scroll');
                const selected = list.querySelector('[aria-pressed="true"]').getBoundingClientRect();
                const bounds = list.getBoundingClientRect();
                return list.scrollTop > 0 && selected.top < bounds.bottom && selected.bottom > bounds.top;
            """), "the selected studied row remains inside the scrolled word list"
        browser.screenshot(snapshots / f"{frontend}-unresolved-elements-{layout}.png")
        personal_source_keys(browser, web, '[data-personal="source"]', f"{other_title}\n{line}" if not web else other_title, line)
        click('[data-personal="back"]', back_label)
        wait_for(lambda: shown(CATALOG["review.title"]), "return from language elements to article review")

    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];",
                                     width, height), "unresolved vocabulary viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        scope = "mistyped" if layout == "wide" else "unfamiliar"
        scope_label = CATALOG[f"review.{scope}_words"]
        click(f'[data-action="review-word-filter"][data-filter="{scope}"]', scope_label)
        wait_for(lambda: shown(missing) and shown(name), "review retains the name without a dictionary definition")
        if web:
            assert browser.run("return document.querySelectorAll('.review-word-row').length === 1;")
        else:
            assert not label_point(browser, CATALOG["a11y.view_item"].format(item="Call"), True)
        tab_to(browser, web, detail, detail_label, exact=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, detail_back, back_label), "focus Back in unresolved Word Detail")
        occurrence = '.review-occurrences [data-action="review-occurrence"]'
        if web:
            assert browser.run("return [...document.querySelectorAll(arguments[0])].map(row => [Number(row.dataset.sentence), row.querySelector('mark').textContent]);", occurrence) == (
                [[1, name], [0, name]] if layout == "wide" else [[0, name], [1, name]])
        wait_for(lambda: shown(missing), "unresolved status is visible in Word Detail")
        if layout == "wide":
            favorite = '[data-action="personal-word-favorite"]'
            if web:
                tab_to(browser, web, favorite, CATALOG["a11y.favorite_word"].format(word=name))
            else:
                tab_to(browser, web, '', CATALOG["favorites.edit_note"], exact=True)
                browser.chord("\ue008", "\ue004")
                wait_for(lambda: has_keyboard_focus(browser, web, '', CATALOG["favorites.save"], exact=True),
                         "focus Favorite beside Edit Note")
            browser.keys("\ue007")
            wait_for(lambda: browser.engine("getPersonalItem", {
                "kind": "word", "selection": selection, "sentence": 1, "unit": 4,
            })["favorite"], "unresolved form can be favorited from Word Detail")
            tab_to(browser, web, detail_back, back_label, reverse=True)
        browser.screenshot(snapshots / f"{frontend}-unresolved-word-{layout}.png")
        tab_to(browser, web, occurrence, line)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', line),
                 "unresolved vocabulary opens its exact original sentence")
        tab_to(browser, web, '[data-action="review-occurrence-back"]', back_label, reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, occurrence, line), "return to the unresolved occurrence row")
        if layout == "wide":
            click('[data-action="review-unfamiliar"]', CATALOG["review.mark_unfamiliar"])
            wait_for(lambda: shown(CATALOG["review.remove_unfamiliar"]), "save familiarity for the unresolved form")
        tab_to(browser, web, detail_back, back_label, reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, detail, detail_label, exact=True), "return to the unresolved result")
        check_elements(layout)
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    assert browser.engine("open", other)["checkpoint"] == partial
    print(f"{frontend} unresolved vocabulary: grouped form, filters, and separate source locations in reviewed and studied articles", flush=True)


def check_review_tabs(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    selection = browser.engine("beginWorkPortion", {
        "trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"], "start": 0, "end": 36,
    })
    session_id = "review-tabs-original"
    study = browser.engine("beginPractice", {"selection": selection, "sessionId": session_id, "inputProfile": {}})
    checkpoint = study["checkpoint"]
    replacement = browser.engine("beginPractice", {
        "selection": selection, "sessionId": "review-tabs-current", "inputProfile": {},
        "replace": {"sessionId": session_id, "expectedVersion": checkpoint["sequence"]},
    })["checkpoint"]
    sentences = study["lesson"]["sentences"]
    words = browser.engine("reviewVocabulary", selection)
    nouns = [row for row in words if any(tag["axis"] == "partOfSpeech" and tag["value"] == "noun"
             for tag in row["sense"].get("classifications", {}).get("tags", []))]
    grammar = [(index, point, item, sentence["text"])
               for index, sentence in enumerate(sentences) for point, item in enumerate(sentence["grammar"])]
    labels = {
        "article": [sentence["text"] for sentence in sentences],
        "word": [row["sense"]["gloss"] for row in words if row["sense"]["gloss"]],
        "grammar": [CATALOG["review.grammar_source"].format(form=item["form"], sentence=line)
                    for _, _, item, line in grammar],
    }
    anchors = {
        "article": ".review-reading p > span[lang]",
        "word": ".review-context-selector > span:nth-child(2)",
        "grammar": ".review-grammar-anchor",
    }
    tabs = {
        "article": CATALOG["review.article_tab"],
        "word": CATALOG["practice.word_tab"],
        "grammar": CATALOG["practice.grammar_tab"],
    }

    def tab_action(tab):
        return f'[data-action="review-tab"][data-tab="{tab}"]'

    def visible_labels(tab, desired=None):
        selector = anchors[tab] if web else (
            "flt-semantics[aria-label]" if tab == "word" else "flt-semantics:not(:has(flt-semantics))")
        return browser.run(PASSAGE_SOURCE_TEXT + """
            const [selector, labels, splitLabels, reading] = arguments;
            const wanted = new Set(labels);
            const matches = {};
            for (const node of document.querySelectorAll(selector)) {
                const names = [node.getAttribute('aria-label') ?? '', reading ? sourceText(node) : node.textContent]
                    .flatMap(name => splitLabels ? name.split(String.fromCharCode(10)) : [name]).map(name => name.trim());
                const text = names.find(name => wanted.has(name));
                if (!text) continue;
                const rect = (reading ? node.querySelector('.sentence-readings') ?? node : node).getBoundingClientRect();
                if (rect.x > 0 && rect.x < innerWidth * .70 && rect.top >= 105 &&
                    rect.bottom < innerHeight - 85 && rect.width > 0 && rect.height > 0) {
                    matches[text] = Math.round(rect.top);
                }
            }
            return Object.keys(matches).length ? matches : null;
        """, selector, desired or labels[tab], not web and tab == "word", web and tab == "article")

    def same_positions(tab, expected):
        current = visible_labels(tab, list(expected)) or {}
        return sum(abs(current.get(label, -2000) - offset) <= 3 for label, offset in expected.items()) >= 2

    def activate(tab, reverse=False):
        tab_to(browser, web, tab_action(tab), tabs[tab], reverse=reverse, exact=True)
        browser.keys("\ue007")
        if web:
            wait_for(lambda: browser.run("""
                return document.querySelector(arguments[0])?.getAttribute('aria-pressed') === 'true';
            """, tab_action(tab)), f"select the {tab} review tab")
        wait_for(lambda: visible_labels(tab), f"review {tab} content")
        wait_for(lambda: has_keyboard_focus(browser, web, tab_action(tab), tabs[tab], exact=True),
                 f"keyboard focus remains on the {tab} review tab")

    def wheel(amount):
        browser.run("""
            const [web, amount] = arguments;
            if (web) return window.scrollBy(0, amount);
            const x = Math.round(innerWidth * .46), y = Math.round(innerHeight * .55);
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: amount, bubbles: true, cancelable: true,
            }));
        """, web, amount)

    def pinned():
        if web:
            return browser.run("return document.querySelector('.review-tabs')?.getBoundingClientRect().top < 3;")
        point = label_point(browser, tabs["article"], True)
        return point and point[1] <= 35

    def source_preview(sentence, start, end):
        line = sentences[sentence]["text"]
        span = "".join(unit["text"] for unit in sentences[sentence]["units"][start:end])
        if web:
            return browser.run("""
                const [line, span, sentence, start, end] = arguments;
                const pane = document.querySelector('.review-source-pane');
                const source = pane?.querySelector('[data-action="review-occurrence"]');
                const top = pane?.getBoundingClientRect().top;
                const tabs = document.querySelector('.review-tabs').getBoundingClientRect();
                return top >= tabs.bottom && top <= tabs.bottom + 30 &&
                    pane.querySelector('p')?.textContent === line && pane.querySelector('mark')?.textContent === span &&
                    Number(source.dataset.sentence) === sentence && Number(source.dataset.start) === start &&
                    Number(source.dataset.end) === end;
            """, line, span, sentence, start, end)
        title = label_point(browser, CATALOG["review.original_sentence"])
        text = label_point(browser, line)
        action = label_point(browser, CATALOG["review.view_article"], True)
        return title and text and action and all(point[0] > 750 for point in (title, text, action)) and 44 <= title[1] <= 95

    def select_deep_source(tab):
        if tab == "word":
            candidates = {row["sense"]["gloss"]: row for row in words
                          if row["occurrences"][0][0] > 0 and row["sense"]["gloss"]}
            wheel(2100)

            def later_rows():
                shown = visible_labels(tab, list(candidates))
                if not shown:
                    wheel(500)
                return shown

            shown = wait_for(later_rows, "later vocabulary rows")
            label = next(iter(shown))
            row = candidates[label]
            sentence, start = row["occurrences"][0]
            end = start + 1
            selector = f'[data-action="review-select-word"][data-word-id="{row["id"]}"]'
        else:
            candidates = {label: entry for label, entry in zip(labels["grammar"], grammar) if entry[0] >= 3}
            shown = wait_for(lambda: visible_labels(tab, list(candidates)), "later grammar occurrences")
            label = next(iter(shown))
            sentence, point, item, _ = candidates[label]
            start, end = item["anchor"]
            selector = f'[data-action="review-select-context"][data-sentence="{sentence}"][data-point="{point}"]'
        if web:
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)
        wait_for(lambda: pinned() and source_preview(sentence, start, end), f"selected {tab} source stays alongside the scrolled list")
        return sentence, start, end

    def check_source_return(tab):
        sentence, start, end = select_deep_source(tab)
        original = visible_labels(tab)
        assert original and len(original) >= 2, (tab, original)
        browser.screenshot(snapshots / f"{frontend}-review-tabs-{tab}-wide.png")
        source = '[data-study-focus="review-pane-source"]'
        source_label = CATALOG["review.view_article"]
        browser.run("""
            const [web, selector, label] = arguments;
            const button = web ? document.querySelector(selector) :
                [...document.querySelectorAll('flt-semantics[role="button"]')].find(node =>
                    (node.getAttribute('aria-label') || node.textContent).trim() === label &&
                    node.getBoundingClientRect().left > innerWidth * .55);
            button?.focus({preventScroll: true});
        """, web, source, source_label)
        wait_for(lambda: has_keyboard_focus(browser, web, source, source_label, exact=True), "focus the pinned source action")
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', sentences[sentence]["text"]),
                 "open and focus the source of the selected scrolled row")
        tab_to(browser, web, '[data-action="review-occurrence-back"]', CATALOG["common.back"], reverse=True)
        browser.keys("\ue007")

        wait_for(lambda: has_keyboard_focus(browser, web, source, source_label, exact=True)
                 and source_preview(sentence, start, end) and same_positions(tab, original),
                 f"return to the same pinned preview and scrolled {tab} rows")
        if tab == "grammar":
            if web:
                browser.click(source)
            else:
                flutter_click(browser, source_label, button=True)
            wait_for(lambda: not pinned() and (browser.run("""
                return document.querySelector('[data-study-focus="source-sentence"]')?.textContent.trim() === arguments[0];
            """, sentences[sentence]["text"]) if web else label_point(browser, sentences[sentence]["text"])),
                     "pointer opens the same original sentence from the pinned preview")
            wheel(-6000)
            back = CATALOG["common.back"]
            if web:
                browser.click('[data-action="review-occurrence-back"]')
            else:
                flutter_click(browser, back, button=True)
            wait_for(lambda: source_preview(sentence, start, end) and same_positions(tab, original),
                     "pointer Back restores the grammar selection and list position")

    def check_noun_filter(layout):
        assert 0 < len(nouns) < len(words)
        noun_label = CATALOG["review.classification.noun"]
        noun_action = '[data-action="review-noun-filter"]'
        all_action = '[data-action="review-word-filter"][data-filter="all"]'
        mistyped_action = '[data-action="review-word-filter"][data-filter="mistyped"]'
        first = nouns[0]
        detail = f'[data-action="review-word-detail"][data-word-id="{first["id"]}"]'
        detail_label = CATALOG["a11y.view_item"].format(item=first["sense"]["headword"])

        def noun_selected():
            if web:
                return browser.run("""
                    return document.querySelector(arguments[0])?.getAttribute('aria-pressed') === 'true' &&
                        document.querySelector('#review-classification-partOfSpeech')?.value === 'noun';
                """, noun_action)
            return browser.run("""
                return [...document.querySelectorAll('flt-semantics[role="switch"], flt-semantics[role="button"]')].some(node =>
                    (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0] &&
                    (node.getAttribute('aria-pressed') === 'true' || node.getAttribute('aria-checked') === 'true'));
            """, noun_label)

        def noun_results():
            if not noun_selected():
                return False
            return browser.run("""
                return JSON.stringify([...document.querySelectorAll('[data-action="review-word-detail"]')]
                    .map(node => node.dataset.wordId)) === JSON.stringify(arguments[0]);
            """, [row["id"] for row in nouns]) if web else label_point(browser, detail_label, True)

        activate("word")
        wheel(-6000)
        wait_for(lambda: not pinned(), "show vocabulary filter controls")
        tab_to(browser, web, noun_action, noun_label, exact=True)
        browser.keys("\ue007")
        wait_for(noun_results, "review noun shortcut filters the word list")
        wait_for(lambda: has_keyboard_focus(browser, web, noun_action, noun_label, exact=True), "keep focus on noun filter")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-review-nouns-{layout}.png")

        tab_to(browser, web, detail, detail_label, exact=True)
        browser.keys("\ue007")
        detail_back = '[data-action="review-word-back"]'
        wait_for(lambda: has_keyboard_focus(browser, web, detail_back, CATALOG["common.back"]), "noun detail focuses Back")
        browser.keys("\ue007")
        wait_for(lambda: noun_results() and has_keyboard_focus(browser, web, detail, detail_label, exact=True),
                 "Back restores the noun filter and detail arrow")

        tab_to(browser, web, mistyped_action, CATALOG["review.mistyped_words"], reverse=True, exact=True)
        browser.keys("\ue007")
        empty = CATALOG["review.no_words"]
        wait_for(lambda: noun_selected() and (
            browser.run("return document.querySelector('main').innerText.includes(arguments[0]);", empty)
            if web else label_point(browser, empty)), "noun filter combines with the mistyped filter")
        tab_to(browser, web, all_action, CATALOG["common.all"], reverse=True, exact=True)
        browser.keys("\ue007")
        wait_for(lambda: visible_labels("word") and not noun_selected(), "All restores the full vocabulary")
        activate("article", reverse=True)

    if web:
        browser.click('[data-action="nav-practice"]')
    else:
        flutter_click(browser, CHINESE["practice"], button=True)
    tab_to(browser, web, '[data-action="archive-toggle"]', CATALOG["history.archive.show"], exact=True)
    browser.keys("\ue007")
    archive_action = f'[data-action="archive-open"][data-session="{session_id}"]'
    archive_label = CATALOG["history.archive.action"].format(title=work["title"])
    wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", archive_action)
             if web else label_point(browser, archive_label, True), "load the archived review row")
    back_action = '[data-action="review-back"]'
    back_label = CATALOG["draft.back_to_library"]
    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];",
                                     width, height), "review tabs viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
            wait_for(lambda: browser.run("return document.hasFocus();"), "focus the resized review window")
        tab_to(browser, web, archive_action, archive_label, exact=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, back_action, back_label), "open the exact archived review")
        expected = {}
        for tab, amount in (("article", 680), ("word", 830), ("grammar", 970)):
            activate(tab)
            wait_for(lambda: not pinned(), f"unvisited {tab} opens at the top")
            if tab == "grammar":
                if web:
                    assert browser.run("""
                        return JSON.stringify([...document.querySelectorAll('#review-grammar-filter option')].slice(1).map(option => Number(option.value)))
                            === JSON.stringify(arguments[0]);
                    """, sorted({index for index, _, _, _ in grammar})), "the long passage picker includes every eligible sentence"
                else:
                    assert label_point(browser, CATALOG["review.grammar_filter"]), "the long passage keeps its sentence picker"
            wheel(amount)
            wait_for(pinned, f"{tab} tabs stay visible while scrolling")
            time.sleep(.35)
            expected[tab] = visible_labels(tab)
            assert expected[tab] and len(expected[tab]) >= 2, (tab, layout, expected[tab])
        for tab in tabs:
            activate(tab, reverse=tab == "article")
            wait_for(pinned, f"{tab} restores its scrolled view")
            wait_for(lambda: same_positions(tab, expected[tab]), f"{tab} restores the same two content positions")
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-review-tabs-{tab}-{layout}.png")
        if layout == "wide":
            for tab in ("word", "grammar", "article"):
                if web:
                    browser.click(tab_action(tab))
                else:
                    flutter_click(browser, tabs[tab], button=True)
                wait_for(lambda: pinned() and same_positions(tab, expected[tab]), f"reopen the scrolled {tab} tab")
                if tab != "article":
                    check_source_return(tab)
        else:
            activate("article", reverse=True)
        check_noun_filter(layout)
        wheel(-6000)
        wait_for(lambda: not pinned() and (web or label_point(browser, back_label, True)),
                 "scroll back to the archive header")
        tab_to(browser, web, back_action, back_label, reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, archive_action, archive_label, exact=True),
                 "Back still restores the archived row")
    assert browser.engine("resumePractice", {"sessionId": session_id})["checkpoint"] == checkpoint
    assert browser.engine("open", selection)["checkpoint"] == replacement
    print(f"{frontend} review tabs: independent tab positions, pinned source previews and exact source return", flush=True)


def passage_analysis_fixture(root):
    root.mkdir()
    runner = root / "analysis"
    runner.write_text(
        "#!/usr/bin/env python3\n"
        "import json, sys, time\n"
        "from pathlib import Path\n"
        "root = Path(sys.argv[0]).parent\n"
        "fixture = json.loads((root / 'passage.json').read_text())\n"
        "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text()\n"
        "system, _, body = prompt.partition('<|im_start|>user\\n')\n"
        "data = json.loads(body.split('<|im_end|>', 1)[0])\n"
        "reference = 'zh-CN' if 'Explain usage in Simplified Chinese' in system or '\\u7b80\\u4f53\\u4e2d\\u6587' in system else 'en'\n"
        "if isinstance(data, list):\n"
        "    event = ['summary', [row['text'] for row in data]]\n"
        "    result = {'text': fixture['summary'], 'evidence': [1]}\n"
        "elif isinstance(data, dict):\n"
        "    sentence = data['sentence']\n"
        "    event = ['context', sentence, reference]\n"
        "    result = {'cards': []}\n"
        "    if sentence == fixture['lines'][0] and reference == 'zh-CN':\n"
        "        surface = fixture.get('grammarSurface', '\\u306f')\n"
        "        candidate = next(row for row in data['candidates'] if row['kind'] == 'grammar' and row['surface'] == surface)\n"
        "        result['cards'].append({'id': candidate['id'], 'span': candidate['span'], 'note': fixture['note']})\n"
        "else:\n"
        "    kind = 'summary-translation' if data == fixture['summary'] else 'translation'\n"
        "    event = [kind, data, reference]\n"
        "    translations = fixture['translations'][reference]\n"
        "    text = translations[fixture['lines'].index(data)] if data in fixture['lines'] else translations[-1]\n"
        "    result = {'text': text}\n"
        "with (root / 'requests.jsonl').open('a', encoding='utf-8') as trace:\n"
        "    trace.write(json.dumps(event) + '\\n')\n"
        "if event[0] == 'context' and event[1] == fixture['lines'][fixture.get('gateIndex', 2)]:\n"
        "    deadline = time.monotonic() + 30\n"
        "    while not (root / 'continue').exists() and time.monotonic() < deadline: time.sleep(0.05)\n"
        "print(json.dumps(result, ensure_ascii=False))\n",
        encoding="ascii",
    )
    runner.chmod(0o700)
    model = root / "model-placeholder.gguf"
    model.touch()
    return {"TYPOLOGUE_LLAMA_COMPLETION": str(runner), "TYPOLOGUE_MODEL": str(model)}


def check_study_grammar_scroll(browser, frontend, snapshots, widescreen_only, fixture, minimum_viewport=False):
    web = frontend == 'web'
    title = CHINESE['cat'] + '\uff08\u629c\u7c8b\uff09'
    body = ('\u3084\u306f\u308a\u8ab0\u3082\u6765\u3066\u304f\u308c\u306a\u3044\u3002'
            '\u543e\u8f29\u306f\u3068\u3046\u3068\u3046\u96d1\u716e\u3092\u98df\u308f\u306a\u3051\u308c\u3070\u306a\u3089\u306c\u3002')
    note = ('\u300c\u6765\u3066\u300d\u662f\u52a8\u8bcd\u300c\u6765\u308b\u300d\u7684\u3066\u5f62\uff0c'
            '\u8fde\u63a5\u540e\u9762\u7684\u300c\u304f\u308c\u308b\u300d\u3002'
            '\u539f\u53e5\u7684\u300c\u306a\u3044\u300d\u5219\u5426\u5b9a\u4e86\u300c\u304f\u308c\u308b\u300d\u3002')
    imported = browser.engine('importArticle', {
        'requestId': 'study-grammar-scroll', 'language': 'ja', 'title': title,
        'source': {'kind': 'text', 'text': body},
    })
    selection = {**imported['selection'], 'trackId': 'ja-zh-CN'}

    def opened():
        return browser.engine('open', selection)

    study = opened()
    sentences = study['lesson']['sentences']
    grammar = sentences[0]['grammar']
    assert len(grammar) >= 3, grammar
    units = sentences[0]['units']
    start, end = grammar[0]['anchor']
    surface = ''.join(unit['text'] for unit in units[start:end])
    fixture.joinpath('passage.json').write_text(json.dumps({
        'lines': [sentence['text'] for sentence in sentences],
        'grammarSurface': surface, 'gateIndex': 0, 'note': note,
        'summary': '\u8ab0\u3082\u52a9\u3051\u306b\u6765\u305a\u3001\u543e\u8f29\u306f\u96d1\u716e\u3092\u98df\u3079\u3056\u308b\u3092\u5f97\u306a\u3044\u3002',
        'translations': {
            'zh-CN': ['\u8c01\u4e5f\u6ca1\u6765\u3002', '\u6211\u7ec8\u4e8e\u4e0d\u5f97\u4e0d\u5403\u6742\u716e\u4e86\u3002',
                      '\u6ca1\u4eba\u6765\u5e2e\u5fd9\uff0c\u6211\u53ea\u597d\u5403\u6742\u716e\u3002'],
            'en': ['Nobody came.', 'In the end I had to eat the zoni.', 'No one came to help, so I had to eat the zoni.'],
        },
    }), encoding='utf-8')

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run('return !!document.querySelector(arguments[0]);', selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def visible(text):
        return browser.run('return document.body.innerText.includes(arguments[0]);', text) if web else label_point(browser, text)

    def wheel(x, y, amount):
        browser.run("""
            const [x, y, amount] = arguments;
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, composed: true, cancelable: true, clientX: x, clientY: y, deltaY: amount,
            }));
        """, x, y, amount)

    heading = CATALOG['practice.grammar.current_sentence']
    target = grammar[-1]['explanation']['zh-CN']
    last = '[data-grammar-point]:last-child'

    def position():
        if not web:
            point = label_point(browser, grammar[-1]['form'] if minimum_viewport else target)
            top = label_point(browser, heading)
            if minimum_viewport and (not top or not 32 < top[1] < 280):
                return None
            offset = point[1] - top[1] if point and top else 0
            return offset if 28 < offset < 315 else None
        return browser.run("""
            const list = document.querySelector('.study-grammar-list');
            const card = list?.querySelector(arguments[0]);
            if (!card) return null;
            const clip = list.getBoundingClientRect(), rect = card.getBoundingClientRect();
            return list.scrollTop > 0 && rect.top >= clip.top - 1 && rect.top < clip.bottom
                ? Math.round(rect.top - clip.top) : null;
        """, last)

    click('[data-action="nav-practice"]', CHINESE['practice'])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)

    def study_entry():
        if visible(CATALOG['practice.focus.title']):
            return 'study'
        if visible(CHINESE['start']):
            return 'overview'
        return None

    if wait_for(study_entry, 'grammar fixture overview or direct Study') == 'overview':
        click('[data-action="start"]', CHINESE['start'])
    pending = CATALOG['practice.grammar.preparing_more']
    wait_for(lambda: visible(pending), 'ready grammar and the pending label')
    keys = units[study['checkpoint']['unit']]['keys'][0]
    assert len(keys) > 2, keys
    browser.keys(keys[0])
    partial = wait_for(lambda: point if (point := opened()['checkpoint'])['typed'] == keys[0] else None, 'partial word')

    layout = 'wide' if widescreen_only else 'minimum' if minimum_viewport else 'portrait'
    if not widescreen_only:
        width, height = (360, 740) if minimum_viewport else (430, 920)
        browser.size(width, height)
        if minimum_viewport:
            wait_for(lambda: browser.run('return innerWidth === arguments[0] && innerHeight === arguments[1];',
                                         width, height), 'minimum grammar viewport')
        else:
            wait_for(lambda: browser.run('return innerWidth < 768'), 'portrait grammar inspector')
    if web:
        browser.run("document.querySelector('.inspection .grammar').scrollIntoView({block: 'center'});")
        browser.run("const list = document.querySelector('.study-grammar-list'); list.scrollTop = list.scrollHeight;")
    else:
        def expose_panel():
            point = label_point(browser, heading)
            if minimum_viewport:
                if point and 90 < point[1] < 255:
                    return True
                wheel(width - 10, 512, point[1] - 180 if point else 160)
                return False
            if point and point[1] < 510:
                return True
            wheel(220 if widescreen_only else 18, 630, 430)
            return False

        wait_for(expose_panel, 'grammar panel inside the viewport')
        x, y = wait_for(lambda: label_point(browser, heading), 'grammar header in viewport')
        amount = 110 if minimum_viewport else 1000
        wheel(x + 66, y + 76, amount)

        def scroll_to_last():
            if current := position():
                return current
            if minimum_viewport and not expose_panel():
                return None
            if point := label_point(browser, heading):
                wheel(point[0] + 66, point[1] + 76, amount)
            return None

        wait_for(scroll_to_last, 'last grammar point in the scrolled list')
    previous_position = None

    def stable_position():
        nonlocal previous_position
        current = position()
        settled = current if current == previous_position else None
        previous_position = current
        return settled

    if minimum_viewport:
        time.sleep(.45)
    before = wait_for(stable_position, 'settled scrolled grammar card')
    browser.screenshot(snapshots / f'{frontend}-study-grammar-scroll-pending-{layout}.png')
    fixture.joinpath('continue').touch()
    wait_for(lambda: not visible(pending), 'current grammar analysis arrives')
    result = browser.engine('contextualSentenceCards', {'selection': selection, 'reference': 'zh-CN', 'sentence': 0})[0]
    assert result['state'] == 'ready' and any(item['note'] == note for item in result['grammar']), result

    def same_card():
        after = position()
        if after is not None and abs(after - before) <= 2:
            return True
        raise RuntimeError(f'grammar card moved from {before} to {after}')

    wait_for(same_card, 'same grammar card after a note is added above it')
    assert_practice_position(partial, opened()['checkpoint'], 0)
    browser.keys(keys[1])
    typed = wait_for(lambda: point if (point := opened()['checkpoint'])['typed'] == keys[:2] else None, 'typing during grammar inspection')
    if minimum_viewport and web:
        wait_for(lambda: browser.run("""
            const unit = document.querySelector('.line.current .unit.active');
            const nav = document.querySelector('.rail');
            const rect = unit?.getBoundingClientRect();
            return rect && nav && rect.top >= 0 && rect.bottom <= nav.getBoundingClientRect().top;
        """), 'typing target visible above bottom navigation')
        browser.screenshot(snapshots / f'{frontend}-study-grammar-typing-{layout}.png')
        browser.run("document.querySelector('.inspection .grammar').scrollIntoView({block: 'start'});")
    elif minimum_viewport:
        wait_for(lambda: label_point(browser, keys[:2]), 'typing hint visible after input')
        browser.screenshot(snapshots / f'{frontend}-study-grammar-typing-{layout}.png')

        def return_to_card():
            top = label_point(browser, heading)
            if top and 90 < top[1] < 255 and position():
                return True
            wheel(width - 10, 512, top[1] - 180 if top else 90)
            return False

        wait_for(return_to_card, 'outer scroll returns to the grammar list')
    wait_for(same_card, 'same grammar card after a practice save')
    browser.screenshot(snapshots / f'{frontend}-study-grammar-scroll-ready-{layout}.png')

    locate = CATALOG['practice.locate_source_sentence']
    if web:
        source_control = f'{last} [data-action="review-occurrence"]'
        if minimum_viewport:
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center', inline: 'nearest'});",
                        source_control)
            before = wait_for(position, 'grammar card position at source navigation')
        click(source_control, locate)
        start, end = grammar[-1]['anchor']
        span = ''.join(unit['text'] for unit in units[start:end])
        wait_for(lambda: browser.run("return document.querySelector('.review-active-sentence strong')?.textContent === arguments[0];",
                                     span), 'exact grammar span in the original sentence')
    else:
        def source_control():
            explanation = label_point(browser, target)
            top = label_point(browser, heading)
            if minimum_viewport and (not top or not 90 < top[1] < 255):
                expose_panel()
                return None
            if not explanation:
                return None
            bottom = top[1] + 335 if minimum_viewport else None
            point = browser.run("""
            const [after, label, limit] = arguments;
            return [...document.querySelectorAll('flt-semantics[role=button]')]
                .filter(node => (node.getAttribute('aria-label') || node.textContent).trim() === label)
                .map(node => node.getBoundingClientRect())
                .filter(rect => rect.top > after && rect.bottom < Math.min(limit ?? innerHeight, innerHeight)
                    && rect.width > 0 && rect.height > 0)
                .sort((left, right) => left.top - right.top)
                .map(rect => [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)])[0];
            """, explanation[1], locate, bottom)
            if minimum_viewport and not point:
                wheel(top[0] + 66, top[1] + 76, 75)
            return point

        control = wait_for(source_control, 'source button for the last card')
        if minimum_viewport:
            before = wait_for(position, 'grammar card position at source navigation')
        browser.pointer(*control)
        wait_for(lambda: visible(CATALOG['review.article_source_sentence']), 'grammar source page')
    click('[data-action="review-occurrence-back"]', CATALOG['common.back'])
    wait_for(same_card, 'same scrolled grammar card after Back')
    assert_practice_position(typed, opened()['checkpoint'], 0)
    remaining = ''.join(unit['keys'][0] for unit in units[typed['unit'] + 1:] if unit['keys'])
    browser.keys(keys[len(typed['typed']):] + remaining)
    wait_for(lambda: opened()['checkpoint']['sentence'] == 1, 'typing moves to the next sentence')
    next_explanation = sentences[1]['grammar'][0]['explanation']['zh-CN']
    if web:
        wait_for(lambda: browser.run("""
            const list = document.querySelector('.study-grammar-list');
            return list?.scrollTop === 0 && list.querySelector('.grammar-point p')?.textContent === arguments[0];
        """, next_explanation), 'next sentence starts at its first grammar card')
    else:
        wait_for(lambda: visible(next_explanation), 'first grammar card for the next sentence')
    print(f'{frontend}: grammar position survives analysis, typing and Back, then resets for the next sentence', flush=True)


def check_passage_analysis(browser, frontend, snapshots, widescreen_only, fixture):
    web = frontend == "web"
    library = browser.engine("library")
    assert library["canPreparePassageAnalysis"], library
    work = current_work(library, "soseki-i-am-a-cat")
    address = {"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"]}
    selected = browser.engine("beginWorkPortion", {**address, "start": 0, "end": 5})
    run_id = "background-passage-study"
    study = browser.engine("beginPractice", {"selection": selected, "sessionId": run_id, "inputProfile": {}})
    lines = [line["text"] for line in study["lesson"]["sentences"]]
    assert len(lines) == 5 and lines[0] == CHINESE["cat"] + "\u3002"
    note = "\u8fd9\u91cc\u7684\u8bdd\u9898\u662f\u53d9\u8ff0\u8005\u81ea\u5df1\u3002"
    fixture_data = {
        "lines": lines, "note": note,
        "summary": "\u540d\u524d\u306e\u306a\u3044\u732b\u304c\u751f\u307e\u308c\u305f\u9803\u3092\u632f\u308a\u8fd4\u308b\u3002",
        "translations": {
            "zh-CN": [
                "\u6211\u662f\u732b\u3002", "\u8fd8\u6ca1\u6709\u540d\u5b57\u3002",
                "\u6211\u5b8c\u5168\u4e0d\u77e5\u9053\u81ea\u5df1\u51fa\u751f\u5728\u54ea\u91cc\u3002",
                "\u53ea\u8bb0\u5f97\u5728\u4e00\u4e2a\u9634\u6697\u6f6e\u6e7f\u7684\u5730\u65b9\u55b5\u55b5\u53eb\u3002",
                "\u6211\u5c31\u662f\u5728\u8fd9\u91cc\u7b2c\u4e00\u6b21\u770b\u5230\u4eba\u7c7b\u3002",
                "\u4e00\u53ea\u65e0\u540d\u732b\u56de\u5fc6\u51fa\u751f\u65f6\u7684\u60c5\u5f62\u3002",
            ],
            "en": [
                "I am a cat.", "I have no name yet.", "I have no idea where I was born.",
                "I only remember mewing in a dark, damp place.", "This was where I first saw a human being.",
                "A nameless cat recalls the time when he was born.",
            ],
        },
    }
    fixture.joinpath("passage.json").write_text(json.dumps(fixture_data), encoding="utf-8")
    keys = (study.get("inputKeys") or [[unit["keys"] for unit in study["lesson"]["sentences"][0]["units"]]])[0]
    first = keys[study["checkpoint"]["unit"]][0][0]
    partial = browser.engine("input", {
        "selection": selected, "sequence": study["checkpoint"]["sequence"], "key": first,
    })["checkpoint"]
    assert partial["accepted"] == 1 and partial["typed"] == first, partial

    def trace():
        log = fixture / "requests.jsonl"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.is_file() else []

    def cards(index, selection=selected, reference="zh-CN"):
        return browser.engine("contextualSentenceCards", {
            "selection": selection, "reference": reference, "sentence": index,
        })[0]

    def ready(selection, sentences):
        return all(cards(index, selection, reference)["state"] == "ready"
                   for index in range(len(sentences)) for reference in ("zh-CN", "en"))

    def check_trace(events, sentences, selection):
        for kind, source, *_ in events:
            if kind == "summary":
                assert source == sentences, events
            elif kind == "summary-translation":
                assert source == fixture_data["summary"], events
            else:
                assert source in sentences, events
        for reference in ("zh-CN", "en"):
            contextual = [event[1] for event in events if event[0] == "context" and event[2] == reference]
            assert sorted(contextual) == sorted(sentences), events
            translations = browser.engine("sentenceTranslations", {
                "source": {"kind": "study", "selection": selection},
                "reference": reference, "indexes": list(range(len(sentences))),
            })
            assert [value["state"] for value in translations] == ["ready"] * len(sentences), translations

    def checkpoint():
        return browser.engine("previewArticleOverview", selected)["checkpoint"]

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector(arguments[0]);
                return control?.getClientRects().length && !control.disabled;
            """, selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def note_visible():
        if web:
            return browser.run("return document.querySelector('.study-grid')?.innerText.includes(arguments[0]);", note)
        return label_point(browser, note)

    range_label = portion_range_label(0, 5)
    resume_label = CATALOG["portion.resume_range"].format(title=work["title"], range=range_label)
    resume_button = f'[data-action="resume-portion"][data-portion="{selected["lessonId"]}"]'

    def resume():
        click(resume_button, resume_label)
        wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');") if web
                 else label_point(browser, CHINESE["focus"]), "resumed portion study")
        resumed = checkpoint()
        fields = ("sessionId", "accepted", "errors", "sentence", "unit", "typed")
        assert all(resumed[key] == partial[key] for key in fields), (partial, resumed)
        return resumed

    assert all(cards(index)["state"] == "unavailable" for index in range(len(lines)))
    assert not trace()
    click('[data-action="nav-practice"]', CHINESE["practice"])
    resumed = resume()
    wait_for(lambda: ["context", lines[2], "zh-CN"] in trace(), "analysis beyond next sentence")
    assert checkpoint() == resumed and cards(2)["state"] == "pending"
    click('[data-action="back"]', CHINESE["back"])
    wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", resume_button) if web
             else label_point(browser, resume_label), "returned to practice library")
    fixture.joinpath("continue").touch()
    wait_for(lambda: cards(2)["state"] == "ready", "in-flight result committed")
    time.sleep(.75)
    assert not any(event[0] in ("context", "translation") and event[1] in lines[3:] for event in trace()), trace()
    assert all(cards(index)["state"] == "unavailable" for index in (3, 4))

    resumed = resume()
    wait_for(lambda: ready(selected, lines), "all accepted sentences prepared after resuming")
    wait_for(note_visible, "prepared context rendered in Study")
    assert checkpoint() == resumed
    browser.screenshot(snapshots / f"{frontend}-passage-analysis-wide.png")
    click('[data-action="nav-practice"]', CHINESE["practice"])
    check_trace(trace(), lines, selected)

    title = "I Am a Cat: Opening excerpt"
    excerpt = lines[:3]
    imported = browser.engine("importArticle", {
        "requestId": "background-passage-review", "language": "ja", "title": title,
        "source": {"kind": "text", "text": "".join(excerpt)},
    })
    review = {**imported["selection"], "trackId": "ja-zh-CN"}
    lesson = browser.engine("open", review)["lesson"]
    assert [line["text"] for line in lesson["sentences"]] == excerpt
    keys = "".join(unit["keys"][0] for line in lesson["sentences"] for unit in line["units"] if unit["keys"])
    for sequence, key in enumerate(keys):
        assert not browser.engine("input", {"selection": review, "sequence": sequence, "key": key})["rejected"]
    completed = browser.engine("open", review)["checkpoint"]
    assert completed["complete"] and completed["errors"] == 0
    assert all(cards(index, review)["state"] == "unavailable" for index in range(len(excerpt)))
    prior = len(trace())
    click('[data-action="nav-practice"]', CHINESE["practice"])
    click(f'[data-lesson="{review["lessonId"]}"]', title)
    wait_for(lambda: browser.run("return !!document.querySelector('.review-tabs');") if web
             else label_point(browser, CATALOG["review.title"]), "completed excerpt in review")
    wait_for(lambda: ready(review, excerpt), "missing analysis prepared automatically in completed review")
    check_trace(trace()[prior:], excerpt, review)
    assert browser.engine("open", review)["checkpoint"] == completed
    if not widescreen_only:
        browser.size(430, 920)
        wait_for(lambda: browser.run("return innerWidth < 768;"), "portrait review viewport")
        click('[data-action="review-tab"][data-tab="grammar"]', CATALOG["practice.grammar_tab"])
        wait_for(lambda: browser.run("return document.querySelector('.review-grid')?.innerText.includes(arguments[0]);", note)
                 if web else label_point(browser, note), "prepared context rendered in portrait Review")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-passage-analysis-review-portrait.png")
    print(f"{frontend} passage analysis: accepted range prepared, paused on leaving, resumed with cached results and pinned input, completed review filled", flush=True)


def check_personal(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    selected = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    expected = browser.engine("open", selected)
    lesson = expected['lesson']
    original = lesson['sentences'][0]['text']
    credit = browser.engine('library')['sources'][lesson['source']]
    source = '[data-personal="source"]'
    keys = "".join(unit["keys"][0] for line in expected["lesson"]["sentences"]
                   for unit in line["units"] if unit["keys"])
    for sequence, key in enumerate(keys):
        browser.engine("input", {"selection": selected, "sequence": sequence, "key": key})
    assert browser.engine("open", selected)["checkpoint"]["complete"]

    def visible(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def button(selector, text, role=False):
        if web:
            wait_for(
                lambda: browser.run("return !!document.querySelector(arguments[0]);", selector),
                text,
            )
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, text, button=role)

    def capture(label):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{label}.png")

    def resize(portrait):
        size = (390, 740) if portrait else (1320, 880)
        browser.size(*size)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", portrait),
                 "personal study viewport")
        if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
            focus_x11_window(*size)
            wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in the resized personal view')

    def overview_round_trip(address, lesson, layout=None):
        action = '[data-personal="open-overview"]'
        action_label = CATALOG['review.open_article_overview']
        back = CATALOG['common.back']
        checkpoint = browser.engine('previewArticleOverview', address)['checkpoint']
        lines = [row['text'] for row in lesson['sentences']]
        compact_flutter_browser = not web and browser.run("""
            return innerWidth < 768 && !!document.querySelector('script[src="/_typologue/bridge.js"]');
        """)
        tab_to(browser, web, action, action_label)
        if compact_flutter_browser:
            # The semantic nodes can retain their prior scroll transform over a correctly painted source view.
            time.sleep(.25)
            source_paint = browser.remote("GET", "/screenshot")
        else:
            top = focused_top(browser)
        browser.keys('\ue007')
        wait_for(lambda: browser.run("return document.querySelector('.page-header h1')?.textContent === arguments[0];", CATALOG['article.overview'])
                 if web else visible(CATALOG['article.overview']) and not visible(action_label), 'source article overview')
        assert visible(lesson['title'])
        if web:
            assert browser.run(PASSAGE_SOURCE_TEXT +
                               "return [...document.querySelectorAll('.overview-passage p')].map(sourceText);") == lines
            assert not browser.run("return !!document.querySelector('.overview-start');")
        else:
            assert all(visible(line) for line in lines)
            assert not visible(CATALOG['practice.begin'])
        if lesson.get('summary'):
            wait_for(lambda: visible(lesson['summary']['text']), 'authored summary in the source overview')
        if layout:
            capture(f'personal-overview-{layout}')
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="overview-back"]', back),
                 'article overview Back receives focus')
        if layout == 'wide':
            speech = browser.engine('previewArticleOverview', address)['overviewSpeech']
            if speech['passageClip']:
                clip = browser.engine('speakOverview', {'selection': address, 'part': 'passage'})
            else:
                clip = browser.engine('speak', {'selection': address, 'sentence': speech['sentenceClips'][0]})
            browser.run("""
                const audio = HTMLMediaElement.prototype;
                const state = window.typologuePersonalAudio = {play: audio.play, pause: audio.pause, played: [], paused: []};
                audio.play = function () { state.played.push(this.src); return Promise.resolve(); };
                audio.pause = function () { state.paused.push(this.src); return state.pause.call(this); };
            """)
            try:
                tab_to(browser, web, '[data-action="speak-passage"]', CATALOG['a11y.read_article'])
                browser.keys('\ue007')
                wait_for(lambda: browser.run('return typologuePersonalAudio.played.includes(arguments[0]);', clip),
                         'the exact source article recording plays')
                tab_to(browser, web, '[data-action="overview-back"]', back, reverse=True)
                browser.keys('\ue007')
                wait_for(lambda: browser.run('return typologuePersonalAudio.paused.includes(arguments[0]);', clip),
                         'returning to the source stops overview playback')
            finally:
                browser.run("""
                    HTMLMediaElement.prototype.play = typologuePersonalAudio.play;
                    HTMLMediaElement.prototype.pause = typologuePersonalAudio.pause;
                    delete window.typologuePersonalAudio;
                """)
        else:
            browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, action, action_label), 'focus restored to open overview on the source page')
        if compact_flutter_browser:
            wait_for(lambda: browser.remote("GET", "/screenshot") == source_paint,
                     'compact Flutter browser restores the painted source viewport')
        else:
            returned = focused_top(browser)
            assert abs(top - returned) <= 2, (top, returned)
        assert browser.engine('previewArticleOverview', address)['checkpoint'] == checkpoint

    resize(False)
    empty_favorites = browser.engine("listSavedItems", {"filter": "word"})
    if not empty_favorites["items"]:
        assert "levelOptions" not in empty_favorites
        button('[data-action="nav-favorites"]', CATALOG["nav.favorites"], role=True)
        wait_for(lambda: visible(CATALOG["favorites.empty"]), "empty word favorites")
        assert not visible(CATALOG["draft.error"]), "empty favorites without level options should load"
    button('[data-action="nav-practice"]', CATALOG["nav.practice"])
    button('[data-lesson="soseki-cat-opening"]', CHINESE["cat"], role=True)
    button('[data-action="personal-elements"]', CATALOG["review.language_elements"])
    wait_for(lambda: visible(CATALOG["review.source_articles"]), "article element and source")
    capture("personal-elements-wide")
    if not widescreen_only:
        resize(True)
        capture("personal-elements-portrait")
        resize(False)
    if web:
        button('[data-personal="back"]', CATALOG["common.back"])
    else:
        def wide_back():
            point = label_point(browser, CATALOG["common.back"], button=True)
            return point if point and point[0] > 174 else None
        browser.pointer(*wait_for(wide_back, "Back in widescreen Language Elements"))
    wait_for(lambda: visible(CATALOG["review.title"]), "return to article review")
    button('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
    cat = "\u732b"
    word_label = CATALOG["a11y.view_item"].format(item=cat)
    button(f'[data-action="review-word-detail"][aria-label="{word_label}"]', word_label, role=True)
    favorite_label = CATALOG["a11y.favorite_word"].format(word=cat)
    if web:
        button('[data-action="personal-word-favorite"]:enabled', favorite_label)
    else:
        favorite = wait_for(lambda: browser.run("""
            const group = [...document.querySelectorAll('flt-semantics[role=group]')]
                .find(node => node.getAttribute('aria-label') === arguments[0]);
            const rect = group?.querySelector('flt-semantics[role=button][flt-tappable]')?.getBoundingClientRect();
            return rect?.width ? [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)] : null;
        """, favorite_label), 'enabled word bookmark')
        browser.pointer(*favorite)
    wait_for(
        lambda: browser.engine("listSavedItems", {"filter": "word"})["items"], "saved word"
    )
    note_action = '[data-action="personal-word-note"]'
    note_label = CATALOG["favorites.edit_note"]
    note_back = '[data-personal="back"]'
    back_label = CATALOG["common.back"]

    def open_note_with_keyboard():
        tab_to(browser, web, note_action, note_label, exact=True)
        time.sleep(.25)
        top = focused_top(browser)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, note_back, back_label, exact=True), "Back focuses in the note editor")
        return top

    for portrait in ([False] if widescreen_only else [False, True]):
        resize(portrait)
        top = open_note_with_keyboard()
        if portrait:
            tab_to(browser, web, '[data-personal="cancel-note"]', CATALOG["common.cancel"], exact=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, note_action, note_label, exact=True), "Back or Cancel restores Edit Note")
        if web or not portrait:
            assert abs(focused_top(browser) - top) <= 3
        else:
            assert 0 < focused_top(browser) < 660
        assert not browser.engine("listSavedItems", {"filter": "notes"})["items"]
        capture(f"personal-note-return-{'portrait' if portrait else 'wide'}")
    resize(False)
    open_note_with_keyboard()
    if web:
        button('.personal-note-anchor', CATALOG["favorites.note_on_occurrence"])
        wait_for(lambda: browser.run("return document.querySelector('#personal-note-anchor')?.checked;"),
                 "checked note attachment")
        button("#personal-note", CATALOG["favorites.notes"])
    else:
        flutter_click(browser, CATALOG["favorites.note_on_occurrence"])
        flutter_click(browser, CATALOG["favorites.notes"])
    note_text = "Keep this word with its source."
    browser.keys(note_text)
    capture("personal-note-wide")
    if not widescreen_only:
        resize(True)

        def visible_note_actions():
            return browser.run("""
                const [web, cancel, save, navigation] = arguments;
                const labeledButton = label =>
                    [...document.querySelectorAll('flt-semantics[role="button"]')].find(node =>
                        (node.getAttribute('aria-label') || node.textContent || '').trim() === label);
                const controls = web
                    ? ['cancel-note', 'save-note'].map(action => document.querySelector(`[data-personal="${action}"]`))
                    : [cancel, save].map(labeledButton);
                const practice = web ? document.querySelector('[data-action="nav-practice"]') : labeledButton(navigation);
                const navigationTop = practice?.getBoundingClientRect().top ?? innerHeight;
                const bounds = controls.map(control => control?.getBoundingClientRect().toJSON());
                if (bounds.every(rect => rect && rect.top >= 0 && rect.bottom <= navigationTop && rect.height >= 43)) {
                    return bounds;
                }
                if (web) {
                    controls[1]?.scrollIntoView({block: 'center'});
                } else {
                    const x = 7, y = Math.round(innerHeight * .72);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 125, bubbles: true, cancelable: true,
                    }));
                }
                return null;
            """, web, CATALOG["common.cancel"], CATALOG["favorites.save_note"], CATALOG["nav.practice"])

        action_bounds = wait_for(visible_note_actions, "unclipped portrait note actions")
        cancel, save = action_bounds
        assert cancel["left"] < save["left"] and abs(cancel["top"] - save["top"]) <= 1, action_bounds
        assert abs(cancel["width"] - save["width"]) <= 1, action_bounds
        capture("personal-note-portrait")
    personal_source_keys(browser, web, source, original, original,
                         lambda: overview_round_trip(selected, expected['lesson']))
    tab_to(browser, web, '[data-personal="save-note"]:enabled', CATALOG["favorites.save_note"])
    browser.keys('\ue007')
    saved = wait_for(lambda: browser.engine("listSavedItems", {"filter": "notes"})["items"], "durable note")
    assert saved[0]["notes"][0]["anchorId"] == saved[0]["anchors"][0]["id"], saved[0]["notes"]
    assert saved[0]["notes"][0]["text"] == note_text, saved[0]["notes"]
    wait_for(lambda: has_keyboard_focus(browser, web, note_action, note_label, exact=True), "saving restores Edit Note")
    if not widescreen_only:
        resize(False)
    button('[data-action="nav-favorites"]', CATALOG["nav.favorites"], role=True)
    wait_for(lambda: visible(note_text), "favorite and its note")
    capture("personal-favorites-wide")

    saved_edit = '[data-personal="note"][data-index="0"]'
    saved_target = {"kind": "saved", "id": saved[0]["id"]}

    def saved_note_edit_focused(text):
        if not has_keyboard_focus(browser, web, saved_edit, note_label, exact=True):
            return False
        if web:
            return True
        point = label_point(browser, text)
        return point and abs(point[1] - focused_top(browser) - 20) <= 22

    def open_saved_note(text):
        if not web:
            def reveal_note():
                point = label_point(browser, text)
                if point and browser.run("""
                    const [y, editLabel] = arguments;
                    if (innerWidth < 768) return 20 <= y && y < innerHeight - 80;
                    return [...document.querySelectorAll('flt-semantics[role="button"]')].some(button => {
                        if ((button.getAttribute('aria-label') || button.textContent).trim() !== editLabel) return false;
                        const rect = button.getBoundingClientRect();
                        return rect.width > 0 && rect.height > 0 && rect.left >= 0 && rect.right <= innerWidth &&
                            rect.top >= 0 && rect.bottom <= innerHeight && rect.top <= y && y <= rect.bottom;
                    });
                """, point[1], note_label):
                    return point
                browser.run("""
                    const x = innerWidth < 768 ? 5 : 190, y = 460;
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 220, bubbles: true, composed: true, cancelable: true,
                    }));
                """)
            wait_for(reveal_note, "visible saved note and its edit action")
        for _ in range(3):
            tab_to(browser, web, saved_edit, note_label, exact=True, max_steps=40)
            if saved_note_edit_focused(text):
                break
            browser.keys('\ue004')
            time.sleep(.12)
        else:
            raise AssertionError("Could not focus the existing note edit action")
        if web:
            browser.run("document.activeElement.scrollIntoView({block: 'center'});")
        top = focused_top(browser)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, note_back, back_label, exact=True),
                 "Back focuses in the editor opened from Favorites")
        return top

    def edit_field():
        button("#personal-note", CATALOG["favorites.notes"])

    for portrait in ([False] if widescreen_only else [False, True]):
        resize(portrait)
        original_top = open_saved_note(note_text)
        edit_field()
        browser.keys(" Unsaved addition.")
        if portrait:
            tab_to(browser, web, '[data-personal="cancel-note"]', CATALOG["common.cancel"], exact=True)
        else:
            tab_to(browser, web, note_back, back_label, exact=True, reverse=True)
        browser.keys('\ue007')
        wait_for(lambda: saved_note_edit_focused(note_text), "return to the existing note edit action in Favorites")
        assert abs(focused_top(browser) - original_top) <= 3
        assert browser.engine("getPersonalItem", saved_target)["notes"] == saved[0]["notes"]
        capture(f"personal-favorite-note-return-{'portrait' if portrait else 'wide'}")
    resize(False)

    def capture_overview(layout):
        wait_for(lambda: visible(lesson['author']) and visible(credit['name']), 'saved source credits')
        if web:
            assert browser.run("return document.querySelector('.review-detail .reading a')?.getAttribute('href');") == credit['url']
            assert browser.run("return document.querySelector('.personal-highlight strong')?.textContent;") == cat
        check_original_sentence_layout(browser, web, with_speaker=True)
        capture(f'personal-source-keyboard-{layout}')
        overview_round_trip(selected, expected['lesson'], layout)

    personal_source_keys(browser, web, source, original, original, lambda: capture_overview('wide'))
    if not widescreen_only:
        resize(True)
        capture("personal-favorites-portrait")
        personal_source_keys(browser, web, source, original, original, lambda: capture_overview('portrait'))
        resize(False)
    browser.run("""
        const bridge = window.__TAURI__;
        window.typologueSavedSourceBridge = bridge;
        window.typologueLongSourceContext = false;
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const value = await bridge.core.invoke(command, args);
            if (args?.request?.operation !== 'getPersonalSource') return value;
            if (window.typologueLongSourceContext) {
                const preceding = Array.from({length: 14}, () =>
                    ({text: 'A preceding line of the original passage.', highlighted: false}));
                return {...value, context: [...preceding, ...value.context]};
            }
            return {...value, available: false, hasAudio: false, context: []};
        }}};
    """)
    try:
        if not widescreen_only:
            resize(True)
            browser.run("window.typologueLongSourceContext = true;")
            def check_long_source():
                if not web:
                    wait_for(lambda: label_point(browser, CATALOG["a11y.read_original_sentence"]),
                             "speaker visible after scrolling the anchored sentence")
                check_original_sentence_layout(browser, web, with_speaker=True)

            personal_source_keys(browser, web, source, original, original, check_long_source)
            browser.run("window.typologueLongSourceContext = false;")
            resize(False)

        def check_unavailable_source():
            wait_for(lambda: visible(original), 'saved excerpt remains visible')
            assert visible(lesson['author']) and visible(credit['name'])
            assert not (browser.run('return !!document.querySelector(\'[data-personal="speak-sentence"]\');') if web
                        else label_point(browser, CATALOG['a11y.read_original_sentence']))
            assert not visible(CATALOG['review.open_article_overview'])

        personal_source_keys(browser, web, source, original, CATALOG['favorites.source_unavailable'], check_unavailable_source)
    finally:
        browser.run("""
            window.__TAURI__ = window.typologueSavedSourceBridge;
            delete window.typologueSavedSourceBridge;
            delete window.typologueLongSourceContext;
        """)
    wait_for(lambda: visible(note_text), "note after returning from source")
    button('[data-personal="favorite"]', CATALOG["favorites.remove"], role=True)
    wait_for(lambda: not browser.engine("listSavedItems", {"filter": "word"})["items"], "removed favorite membership")
    button('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"], role=True)
    wait_for(lambda: visible(note_text), "note retained after removing favorite")

    browser.run("""
        const itemId = arguments[0];
        const bridge = window.__TAURI__;
        window.typologueUnavailableEditorBridge = bridge;
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const result = await bridge.core.invoke(command, args);
            const request = args?.request;
            if (request?.operation !== 'getPersonalItem' || request.payload.id !== itemId) return result;
            return {...result, anchors: result.anchors.map(anchor => ({...anchor, available: false, hasAudio: false}))};
        }}};
    """, saved_target["id"])
    try:
        button('[data-personal="filter"][data-filter="word"]', CATALOG["practice.word_tab"], role=True)
        button('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"], role=True)
        wait_for(lambda: visible(note_text), "reload note with an unavailable original")
        open_saved_note(note_text)
        assert not (browser.run("return !!document.querySelector('.personal-editor [data-personal=source]');") if web
                    else label_point(browser, lesson["title"], button=True))
        edit_field()
        browser.keys('\ue010')
        addition = " The original is unavailable."
        updated_note = note_text + addition
        browser.keys(addition)
        tab_to(browser, web, '[data-personal="save-note"]:enabled', CATALOG["favorites.save_note"])
        browser.keys('\ue007')
        wait_for(lambda: saved_note_edit_focused(updated_note), "save restores the edit action in Notes")
        durable = browser.engine("getPersonalItem", saved_target)
        assert durable["notes"][0]["text"] == updated_note, durable["notes"]
        assert durable["notes"][0]["anchorId"] == saved[0]["notes"][0]["anchorId"]
    finally:
        browser.run("""
            window.__TAURI__ = window.typologueUnavailableEditorBridge;
            delete window.typologueUnavailableEditorBridge;
        """)
    open_saved_note(updated_note)
    tab_to(browser, web, '[data-personal="delete-note"]', CATALOG["favorites.delete_note"])
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-personal="filter"][data-filter="notes"]',
                                         CATALOG["favorites.notes"], exact=True),
             "deleting the final note focuses the empty Notes tab")
    assert not browser.engine("listSavedItems", {"filter": "notes"})["items"]

    title = 'I Am a Cat: Opening excerpt'
    lines = [line['text'] for line in expected['lesson']['sentences']]
    first = browser.engine('importArticle', {'requestId': 'personal-overview-original', 'language': 'ja', 'title': title,
                                          'source': {'kind': 'text', 'text': ''.join(lines)}})
    pinned = {**first['selection'], 'trackId': 'ja-zh-CN'}
    target = {'kind': 'sentence', 'selection': pinned, 'sentence': 0}
    favorite = browser.engine('editPersonalItem', {'target': target, 'expectedVersion': 0,
                              'mutationId': 'pin-original-overview', 'action': 'setFavorite', 'favorite': True})
    assert favorite['favorite']
    replacement = '\u3069\u3053\u3067\u751f\u308c\u305f\u304b\u3068\u3093\u3068\u898b\u5f53\u304c\u3064\u304b\u306c\u3002'
    updated = browser.engine('importArticle', {'requestId': 'personal-overview-edit', 'language': 'ja', 'title': title,
             'source': {'kind': 'text', 'text': replacement},
             'edit': {'articleId': first['articleId'], 'expectedRevision': first['revision']}})
    assert updated['revision'] > first['revision']
    old = browser.engine('previewArticleOverview', pinned)
    assert [row['text'] for row in old['lesson']['sentences']] == lines
    sessions = browser.engine('listPracticeSessions', {})
    button('[data-personal="filter"][data-filter="sentence"]', CATALOG['practice.sentence_tab'], role=True)
    wait_for(lambda: visible(title), 'favorite from the pinned revision')

    pinned_target = {"kind": "saved", "id": favorite["itemId"]}
    pinned_item = browser.engine("getPersonalItem", pinned_target)
    anchor_id = pinned_item["anchors"][0]["id"]
    assert pinned_item["favorite"] and not pinned_item["notes"]
    clip = browser.engine("speakPersonalSource", {"target": pinned_target, "anchorId": anchor_id, "word": False})

    def play_pinned_sentence():
        overview_round_trip(pinned, old['lesson'])
        tab_to(browser, web, '[data-personal="speak-sentence"]', CATALOG['a11y.read_original_sentence'], exact=True)
        browser.keys('\ue007')
        wait_for(lambda: browser.run("return typologueSourceAudio.played?.src === arguments[0];", clip),
                 "the original sentence recording plays")

    browser.run("""
        const media = HTMLMediaElement.prototype;
        const state = window.typologueSourceAudio = {play: media.play, pause: media.pause};
        media.play = function () { state.played = this; return Promise.resolve(); };
        media.pause = function () { state.paused = this; return state.pause.call(this); };
    """)
    try:
        personal_source_keys(browser, web, source, title, original, play_pinned_sentence)
        assert browser.run("return typologueSourceAudio.paused === typologueSourceAudio.played;")
    finally:
        browser.run("""
            HTMLMediaElement.prototype.play = typologueSourceAudio.play;
            HTMLMediaElement.prototype.pause = typologueSourceAudio.pause;
            delete window.typologueSourceAudio;
        """)
    sentence_filter = '[data-personal="filter"][data-filter="sentence"]'
    notes_filter = '[data-personal="filter"][data-filter="notes"]'

    def toggle_editor_favorite(favorited):
        selector = f'[data-personal="favorite"][aria-pressed="{str(favorited).lower()}"]:enabled'
        label = CATALOG["favorites.remove" if favorited else "favorites.save"]
        tab_to(browser, web, selector, label, exact=True, max_steps=32)
        browser.keys('\ue007')
        wait_for(lambda: browser.engine("getPersonalItem", pinned_target)["favorite"] is not favorited,
                 "changed membership of the sentence while its note editor is open")
        assert bool(browser.engine("listSavedItems", {"filter": "sentence"})["items"]) is not favorited

    for portrait in ([False] if widescreen_only else [True, False]):
        resize(portrait)
        tab_to(browser, web, '[data-study-focus="personal-new-note"]', note_label, exact=True, max_steps=32)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, note_back, back_label, exact=True),
                 "Back focuses in the first note editor")
        edit_field()
        draft = "This draft will be discarded." if portrait else "Keep this sentence from the pinned revision."
        browser.keys(draft)

        toggle_editor_favorite(True)
        assert not browser.engine("listSavedItems", {"filter": "notes"})["items"]
        if portrait:
            toggle_editor_favorite(False)
            toggle_editor_favorite(True)
        personal_source_keys(browser, web, source, title, original)
        tab_to(browser, web, '[data-personal="save-note"]:enabled', CATALOG["favorites.save_note"], exact=True)
        if web:
            assert browser.run("return document.querySelector('#personal-note').value;") == draft
            assert browser.run("""
                const header = document.querySelector('.personal-editor .personal-card .panel-header');
                const speaker = header.querySelector('[data-personal="speak"]');
                const favorite = header.querySelector('[data-personal="favorite"]');
                return !speaker || Math.abs(speaker.getBoundingClientRect().top - favorite.getBoundingClientRect().top) <= 1;
            """), "the editor's speaker and favorite controls stay together beside the sentence"
        capture(f"personal-unfavorited-note-{'portrait' if portrait else 'wide'}")

        if portrait:
            tab_to(browser, web, '[data-personal="cancel-note"]', CATALOG["common.cancel"], exact=True, reverse=True)
            browser.keys('\ue007')
            wait_for(lambda: has_keyboard_focus(browser, web, sentence_filter, CATALOG["practice.sentence_tab"], exact=True),
                     "canceling the first note focuses the empty Sentences tab")
            assert not browser.engine("listSavedItems", {"filter": "notes"})["items"]
            assert not browser.engine("listSavedItems", {"filter": "sentence"})["items"]
            version = browser.engine("getPersonalItem", pinned_target)["version"]
            browser.engine("editPersonalItem", {"target": target, "expectedVersion": version,
                           "mutationId": "first-note-reseed", "action": "setFavorite", "favorite": True})
            button(notes_filter, CATALOG["favorites.notes"], role=True)
            button(sentence_filter, CATALOG["practice.sentence_tab"], role=True)
            wait_for(lambda: visible(title), "restored favorite from the pinned revision")
        else:
            browser.keys('\ue007')
            wait_for(lambda: has_keyboard_focus(browser, web, sentence_filter, CATALOG["practice.sentence_tab"], exact=True),
                     "saving the first note focuses the empty Sentences tab")
            entry, = browser.engine("listSavedItems", {"filter": "notes"})["items"]
            assert entry["id"] == pinned_target["id"] and not entry["favorite"], entry
            note, = entry["notes"]
            assert note["text"] == draft and note["anchorId"] == anchor_id, note
            assert not browser.engine("listSavedItems", {"filter": "sentence"})["items"]
            button(notes_filter, CATALOG["favorites.notes"], role=True)
            wait_for(lambda: visible(draft), "first note remains visible under Notes after removing the favorite")

    assert browser.engine('listPracticeSessions', {}) == sessions
    assert browser.engine('previewArticleOverview', selected)['checkpoint']['complete']
    print(f"{frontend}: pinned sources, note navigation, and first notes after favorite removal preserve progress", flush=True)


def check_speaker_context(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "I Am a Cat: Opening"
    text = "\u3069\u3053\u3067\u751f\u308c\u305f\u304b\u3068\u3093\u3068\u898b\u5f53\u304c\u3064\u304b\u306c\u3002"
    form, lemma = "\u751f\u308c", "\u751f\u308c\u308b"
    selection = browser.engine("importArticle", {
        "requestId": "speaker-context", "language": "ja", "title": title,
        "source": {"kind": "text", "text": text},
    })["selection"]
    studied = browser.engine("beginPractice", {"selection": selection, "sessionId": "speaker-word", "inputProfile": {}})
    units = studied["lesson"]["sentences"][0]["units"]
    unit = next(index for index, row in enumerate(units) if row["text"] == form)
    word_audio = browser.engine("speak", {"selection": selection, "sentence": 0, "unit": unit})
    assert word_audio.startswith("data:audio/wav;base64,"), word_audio[:30]
    checkpoint = studied["checkpoint"]
    keys = (studied.get("inputKeys") or [[row["keys"] for row in units]])[0]
    for key in "".join(row[0] for row in keys if row):
        step = browser.engine("input", {"selection": selection, "sequence": checkpoint["sequence"], "key": key})
        assert not step["rejected"], step
        checkpoint = step["checkpoint"]
    assert checkpoint["complete"], checkpoint

    def click(selector, label, *, scroll=0):
        if web:
            wait_for(lambda: browser.run("return document.querySelector(arguments[0])?.getClientRects().length;",
                                         selector), label)
            browser.click(selector)
            return
        if not scroll:
            flutter_click(browser, label, button=True)
            return

        def reveal():
            point = label_point(browser, label, button=True)
            if not point:
                browser.run("""
                    const x = Math.round(innerWidth * .47), y = Math.round(innerHeight * .7);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: arguments[0], bubbles: true, cancelable: true,
                    }));
                """, scroll)
            return point

        browser.pointer(*wait_for(reveal, label))

    def resize(size):
        browser.size(*size)
        wait_for(lambda: browser.run("return innerWidth === arguments[0] && innerHeight === arguments[1];", *size),
                 "speaker viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*size)
            wait_for(lambda: browser.run("return document.hasFocus();"), "speaker window has keyboard focus")

    def tooltip_pixels(visible, hidden, bounds):
        # Flutter paints this tooltip to CanvasKit and omits it from the accessibility tree.
        return browser.remote("POST", "/execute/async", {"script": """
            const [visible, hidden, bounds, done] = arguments;
            const image = frame => new Promise((resolve, reject) => {
                const bitmap = new Image();
                bitmap.onload = () => resolve(bitmap);
                bitmap.onerror = reject;
                bitmap.src = 'data:image/png;base64,' + frame;
            });
            Promise.all([image(visible), image(hidden)]).then(([shown, dismissed]) => {
                const canvas = document.createElement('canvas');
                canvas.width = shown.width;
                canvas.height = shown.height;
                const context = canvas.getContext('2d');
                const left = Math.max(0, Math.floor(bounds.left - 105));
                const right = Math.min(shown.width, Math.ceil(bounds.right + 105));
                const top = Math.max(0, Math.floor(bounds.top - 45));
                const bottom = Math.min(shown.height, Math.ceil(bounds.bottom + 45));
                const pixels = bitmap => {
                    context.drawImage(bitmap, 0, 0);
                    return context.getImageData(left, top, right - left, bottom - top).data;
                };
                const a = pixels(shown), b = pixels(dismissed);
                let changes = 0;
                for (let y = top; y < bottom; y++) {
                    for (let x = left; x < right; x++) {
                        if (x >= bounds.left - 4 && x <= bounds.right + 4 &&
                            y >= bounds.top - 4 && y <= bounds.bottom + 4) continue;
                        const p = ((y - top) * (right - left) + x - left) * 4;
                        if (a[p] < 130 && b[p] > 160 && b[p] - a[p] > 65) changes++;
                    }
                }
                done(changes);
            }).catch(() => done(0));
        """, "args": [visible, hidden, bounds]})

    def check_speaker(selector, label, view, layout):
        # Keep the pointer away from the control so only keyboard focus can show its tooltip.
        browser.remote("POST", "/actions", {"actions": [{
            "type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
            "actions": [{"type": "pointerMove", "duration": 0, "x": 2, "y": 2}],
        }]})
        tab_to(browser, web, selector, label, exact=True, max_steps=36)
        bounds = browser.run("""
            let node = document.activeElement;
            while (node?.shadowRoot?.activeElement) node = node.shadowRoot.activeElement;
            const {top, right, bottom, left, width, height} = node.getBoundingClientRect();
            return {role: node.getAttribute('role') || node.tagName.toLowerCase(),
                name: (node.getAttribute('aria-label') || node.textContent).trim(), top, right, bottom, left, width, height};
        """)
        assert bounds["role"] == "button" and bounds["name"] == label, bounds
        assert all(abs(bounds[size] - 48) <= 1 for size in ("width", "height")), bounds
        snapshot = snapshots / f"{frontend}-speaker-{view}-{layout}.png"

        if web:
            def tooltip():
                return browser.run("""
                    const tip = document.querySelector('.speaker-tooltip');
                    if (!tip || tip.hidden || tip.textContent !== arguments[0]) return null;
                    const {left, top, right, bottom, width, height} = tip.getBoundingClientRect();
                    return {left, top, right, bottom, width, height, viewport: [innerWidth, innerHeight]};
                """, label)

            tip = wait_for(tooltip, "visible keyboard tooltip " + ascii(label))
            assert tip["width"] > 0 and tip["height"] > 0, tip
            assert 0 <= tip["left"] < tip["right"] <= tip["viewport"][0], tip
            assert 0 <= tip["top"] < tip["bottom"] <= tip["viewport"][1], tip
            if view == "word" and layout == "wide":
                browser.run("window.releaseSpeakerDetail();")
                wait_for(lambda: browser.run("""
                    return !document.querySelector('[data-action="personal-word-favorite"]')?.disabled;
                """), "Word Detail refresh completes")
                assert has_keyboard_focus(browser, web, selector, label, exact=True)
                wait_for(tooltip, "keyboard tooltip persists after Word Detail refresh")
            browser.screenshot(snapshot)
            browser.keys("\ue00c")
            wait_for(lambda: not tooltip(), "Escape dismisses the keyboard tooltip")
        else:
            time.sleep(.3)
            visible = browser.remote("GET", "/screenshot")
            snapshot.parent.mkdir(parents=True, exist_ok=True)
            snapshot.write_bytes(base64.b64decode(visible))
            browser.keys("\ue00c")
            time.sleep(.3)
            hidden = browser.remote("GET", "/screenshot")
            assert tooltip_pixels(visible, hidden, bounds) > 150, (view, layout, bounds)
        assert has_keyboard_focus(browser, web, selector, label, exact=True)
        browser.chord("\ue008", "\ue004")

    sizes = [("wide", (1320, 880))]
    if not widescreen_only:
        sizes.append(("portrait", (430, 920)))
    resize(sizes[0][1])
    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click(f'[data-lesson="{selection["lessonId"]}"]', title)
    click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
    detail = CATALOG["a11y.view_item"].format(item=lemma)
    if web:
        browser.run("""
            const bridge = window.__TAURI__;
            const core = bridge.core;
            window.__TAURI__ = {...bridge, core: {...core, invoke(command, args) {
                const result = core.invoke(command, args);
                if (args?.request?.operation !== 'getPersonalItem') return result;
                return result.then(item => new Promise(resolve => {
                    window.releaseSpeakerDetail = () => {
                        window.__TAURI__ = bridge;
                        resolve(item);
                    };
                }));
            }}};
        """)
    click(f'[data-action="review-word-detail"][aria-label="{detail}"]', detail, scroll=180)
    if web:
        wait_for(lambda: browser.run("return !!window.releaseSpeakerDetail;"), "hold the Word Detail refresh")
        wait_for(lambda: browser.run("return document.querySelector('.review-word-form h2')?.textContent === arguments[0];",
                                     lemma), "dictionary headword in Word Detail")
    else:
        wait_for(lambda: label_point(browser, lemma) and label_point(browser, CATALOG["review.word_form"].format(form=form)),
                 "dictionary headword and inflected form in Word Detail")
    for layout, size in sizes:
        resize(size)
        check_speaker('[data-action="review-word-audio"]', CATALOG["a11y.read_word"].format(word=form), "word", layout)

    work = current_work(browser.engine("library"), "soseki-i-am-a-cat")
    portion = browser.engine("beginWorkPortion", {
        "trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"], "start": 0, "end": 1,
    })
    pending = browser.engine("beginPractice", {"selection": portion, "sessionId": "speaker-portion", "inputProfile": {}})
    units = pending["lesson"]["sentences"][0]["units"]
    keys = (pending.get("inputKeys") or [[row["keys"] for row in units]])[0]
    start = pending["checkpoint"]["unit"]
    answer = "".join(row[0] for row in keys[start:] if row)
    partial = browser.engine("input", {"selection": portion, "sequence": pending["checkpoint"]["sequence"],
                                       "key": answer[0]})["checkpoint"]
    assert partial["typed"] == answer[0] and not partial["complete"], partial
    resize(sizes[0][1])
    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    resume = CATALOG["portion.resume_range"].format(title=work["title"], range=portion_range_label(0, 1))
    click(f'[data-action="resume-portion"][data-portion="{portion["lessonId"]}"]', resume)

    def studying():
        return browser.run("return !!document.querySelector('.work-passage');") if web else label_point(browser, CHINESE["focus"])

    wait_for(studying, "accepted portion entered Study")
    if web:
        click('[data-action="overview"]', CATALOG["practice.summary.view_article"])
    else:
        # The summary card can finish loading while the Study footer is drawn.
        time.sleep(.4)
        flutter_click(browser, CATALOG["practice.summary.view_article"])
    wait_for(lambda: browser.run("return !!document.querySelector('.overview-passage');") if web
             else label_point(browser, CHINESE["overview"]), "accepted portion Overview")
    portion_label = CATALOG["a11y.read_portion"]
    for layout, size in sizes:
        resize(size)
        check_speaker('[data-action="speak-passage"]', portion_label, "portion-overview", layout)
    resize(sizes[0][1])
    click('[data-action="overview-back"]', CATALOG["common.back"])
    wait_for(studying, "returned to portion Study")
    browser.keys(answer[1:])
    completed = wait_for(lambda: checkpoint if (checkpoint := browser.engine(
        "open", portion)["checkpoint"])["complete"] else None, "completed practice on the accepted portion")
    for layout, size in sizes:
        resize(size)
        check_speaker('.portion-completion [data-action="speak-passage"]', portion_label, "portion-completion", layout)
    assert browser.engine("open", portion)["checkpoint"] == completed
    resize(sizes[0][1])
    click('[data-action="review-open"]', CATALOG["review.open"])
    for layout, size in sizes:
        resize(size)
        check_speaker('[data-action="speak-passage"]', portion_label, "portion-review", layout)
    print(f"{frontend}: inflected Word Detail and accepted portion speakers have exact names, 48px targets and keyboard tooltips",
          flush=True)


def check_word_metadata(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "I Am a Cat: Opening"
    passage = "\u3069\u3053\u3067\u751f\u308c\u305f\u304b\u3068\u3093\u3068\u898b\u5f53\u304c\u3064\u304b\u306c\u3002"
    form, lemma = "\u751f\u308c", "\u751f\u308c\u308b"
    article = browser.engine("importArticle", {"requestId": "word-form-ui", "language": "ja",
        "title": title, "source": {"kind": "text", "text": passage}})
    selected = {**article["selection"], "trackId": "ja-zh-CN"}
    direct_id, ime_id = "word-form-smoke-direct", "word-form-smoke-ime"
    address = {"kind": "word", "selection": selected, "sentence": 0, "unit": 2,
               "sense": {"source": "tomoshi", "entry": "1378690:1"}}

    def finish(study):
        line = study["lesson"]["sentences"][0]
        keys = study.get("inputKeys") or [[unit["keys"] for unit in line["units"]]]
        checkpoint = study["checkpoint"]
        for key in "".join(values[0] for values in keys[0] if values):
            step = browser.engine("input", {"selection": selected, "sequence": checkpoint["sequence"], "key": key})
            assert not step["rejected"], step
            checkpoint = step["checkpoint"]
        assert checkpoint["complete"]
        return checkpoint

    direct = browser.engine("beginPractice", {"selection": selected, "sessionId": direct_id, "inputProfile": {"lenient": False}})
    archived_checkpoint = finish(direct)
    time.sleep(1.1)  # Archive timestamps are stored at whole-second resolution.
    ime = browser.engine("beginPractice", {"selection": selected, "sessionId": ime_id,
        "inputProfile": {"mode": "japaneseIme"},
        "replace": {"sessionId": direct_id, "expectedVersion": archived_checkpoint["sequence"]}})
    archive = browser.engine("resumePractice", {"sessionId": direct_id})["session"]
    assert archive["archivedAt"] > archive["endedAt"]
    archive_time = time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime(archive["archivedAt"] / 1000))
    current_checkpoint = finish(ime)

    def click(selector, label, button=True, scroll=0):
        if web:
            wait_for(lambda: browser.run("const node = document.querySelector(arguments[0]); return !!node && !node.disabled;", selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        elif not scroll:
            flutter_click(browser, label, button=button)
        else:
            previous = None

            def reveal():
                nonlocal previous
                point = label_point(browser, label, button)
                if point:
                    stable = point if point == previous else None
                    previous = point
                    return stable
                previous = None
                browser.run("""
                    const x = Math.round(innerWidth * .47), y = Math.round(innerHeight * .7);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: arguments[0], bubbles: true, cancelable: true,
                    }));
                """, scroll)
            browser.pointer(*wait_for(reveal, "Flutter control " + label))

    def found(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def check_form(profile, key):
        if web:
            wait_for(lambda: browser.run("""
                const shownForm = document.querySelector('[data-personal-word-form]');
                const hint = document.querySelector('[data-personal-typing-hint]');
                return shownForm?.innerText.includes(arguments[0]) &&
                    hint?.innerText.includes(arguments[1]) &&
                    Array.from(hint.querySelectorAll('kbd'), item => item.innerText).join(',') === arguments[2];
            """, CATALOG["review.word_form"].format(form=form), profile, key), "pinned form and typing keys")
        else:
            wait_for(lambda: found(CATALOG["review.word_form"].format(form=form)) and found(profile) and found(key),
                     "pinned form and typing keys")

    def check_word_layout():
        return browser.run("""
            const [web, favoriteLabel, noteLabel, formLabel, glossLabel] = arguments;
            const semantics = [...document.querySelectorAll('flt-semantics')];
            const labeled = (label, button = false) => semantics.find(e =>
                (!button || e.getAttribute('role') === 'button') &&
                (e.getAttribute('aria-label') || e.textContent).trim().split('\\n').includes(label));
            const favorite = web ? document.querySelector('[data-action="personal-word-favorite"]')
                : labeled(favoriteLabel, true) || labeled(favoriteLabel);
            const note = web ? document.querySelector('[data-action="personal-word-note"]')
                : labeled(noteLabel, true);
            const form = web ? document.querySelector('[data-personal-word-form]') : labeled(formLabel);
            const card = web ? document.querySelector('.review-word-detail > .card') : null;
            const gloss = web ? [...card?.querySelectorAll('p') || []].find(p => p.textContent === glossLabel)
                : labeled(glossLabel);
            if (!favorite || !note || !form || !gloss) return null;
            const bounds = element => {
                const {left, top, right, bottom, width, height} = element.getBoundingClientRect();
                return {left, top, right, bottom, width, height};
            };
            return {favorite: bounds(favorite), note: bounds(note), form: bounds(form),
                gloss: bounds(gloss), card: card && bounds(card), viewport: innerWidth};
        """, web, CATALOG["a11y.favorite_word"].format(word=lemma), CATALOG["favorites.edit_note"],
             CATALOG["review.word_form"].format(form=form), item["snapshot"]["gloss"])

    def capture_layout(view, layout):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{view}-{layout}.png")
        boxes = wait_for(check_word_layout, f"{layout} Word Detail actions and definition")
        favorite, note = boxes["favorite"], boxes["note"]
        assert abs(favorite["top"] - note["top"]) <= 1, boxes
        assert abs(favorite["height"] - note["height"]) <= 1 and favorite["height"] >= 43, boxes
        assert abs(favorite["width"] - note["width"]) <= 1, boxes
        assert abs(note["left"] - favorite["right"] - 12) <= 1, boxes
        assert boxes["gloss"]["top"] < boxes["form"]["top"] < favorite["top"], boxes
        row_width = note["right"] - favorite["left"]
        if layout == "wide":
            assert abs(row_width - 690) <= 1, boxes
        else:
            assert boxes["viewport"] * .8 < row_width <= boxes["viewport"], boxes
        if web:
            assert abs(boxes["card"]["left"] - favorite["left"]) <= 1, boxes
            assert abs(boxes["card"]["right"] - note["right"]) <= 1, boxes

    def capture(view):
        capture_layout(view, "wide")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768;"), "portrait word metadata")
            capture_layout(view, "portrait")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768;"), "wide word metadata")

    def word_detail():
        click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
        label = CATALOG["a11y.view_item"].format(item=lemma)
        click(f'[data-action="review-word-detail"][aria-label="{label}"]', label, scroll=200)

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click(f'[data-lesson="{selected["lessonId"]}"]', title)
    word_detail()
    check_form(CATALOG["settings.typing.japanese_ime"], form)
    item = browser.engine("getPersonalItem", address)
    assert item["wordOccurrence"]["planId"] == ime["planId"]
    assert item["wordOccurrence"]["typingHint"]["keys"] == [form]
    assert item["snapshot"]["label"] == lemma
    assert item["snapshot"]["classifications"]["source"] == "tomoshi"
    wait_for(lambda: found(item["snapshot"]["classifications"]["sourceName"]) and
             found(item["snapshot"]["classifications"]["edition"]), "dictionary classification provenance")
    capture("word-occurrence-ime")
    click('[data-action="review-word-back"]', CATALOG["common.back"], button=False)
    click('[data-action="personal-elements"]', CATALOG["review.language_elements"], button=False, scroll=-250)
    choices = browser.engine("listArticleElements", {"selection": selected, "kind": "word"})["choices"]
    index = next(index for index, row in enumerate(choices)
                 if row["target"]["sense"] == address["sense"])
    click(f'[data-personal="choose"][data-index="{index}"]', lemma, scroll=200)
    check_form(CATALOG["settings.typing.japanese_ime"], form)

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click('[data-action="archive-toggle"]', CATALOG["history.archive.show"], scroll=250)
    archived_action = f'[data-action="archive-open"][data-session="{direct_id}"]'
    archived_label = CATALOG["history.archive.action"].format(title=title)
    back_action = '[data-action="review-back"]'
    back_label = CATALOG["draft.back_to_library"]

    def focused_review_header():
        if not has_keyboard_focus(browser, web, back_action, back_label):
            return False
        top = focused_top(browser)
        if web:
            return 0 <= top <= 80
        heading = label_point(browser, CATALOG["review.title"])
        return heading and 0 <= top and abs(top - heading[1]) <= 36

    for layout in ['wide'] if widescreen_only else ['wide', 'portrait']:
        if layout == 'portrait':
            browser.size(430, 920)
            wait_for(lambda: browser.run("return innerWidth < 768;"), "portrait archive")
            if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
                focus_x11_window(430, 920)
                wait_for(lambda: browser.run('return document.hasFocus();'), 'keyboard focus in the resized archive')
        wait_for(lambda: found(archive_time), 'archive records show the restart time')
        tab_to(browser, web, archived_action, archived_label)
        before = focused_top(browser)
        browser.keys('\ue007')
        wait_for(focused_review_header, 'Back gets visible focus beside the archived review heading')
        wait_for(lambda: found(archive_time), 'archived review shows the restart time')
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, archived_action, archived_label)
                 and abs(focused_top(browser) - before) <= 2, 'return to the exact focused record and scroll')
        browser.screenshot(snapshots / f"{frontend}-archived-practice-keyboard-{layout}.png")
    if not widescreen_only:
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768;"), "wide archive")
    click(archived_action, archived_label, scroll=180)
    word_detail()
    strict = CATALOG["review.typing_romaji_strict"]
    check_form(strict, "umare")
    archived = browser.engine("getPersonalItem", {**address, "sessionId": direct_id})
    assert archived["wordOccurrence"]["planId"] == direct["planId"]
    capture("word-occurrence-archive")
    click('[data-action="personal-word-favorite"]', CATALOG["a11y.favorite_word"].format(word=lemma), button=False)
    saved = wait_for(lambda: browser.engine("listSavedItems", {"filter": "word"})["items"], "saved anchored word")[0]
    assert saved["id"] == item["id"]
    assert saved["snapshot"]["wordForm"]["typingHint"]["keys"] == ["umare"]
    click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
    check_form(strict, "umare")
    assert browser.engine("resumePractice", {"sessionId": direct_id})["checkpoint"] == archived_checkpoint
    assert browser.engine("open", selected)["checkpoint"] == current_checkpoint
    print(f"{frontend}: verified inflected form, exact IME and archived direct inputs, and saved-word hint", flush=True)


def check_favorite_word_filters(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    cat, name, eat = "\u732b", "\u540d\u524d", "\u98df\u3079\u308b"
    for label, entry in ((cat, "1467640:1"), (name, "1531710:1"), (eat, "1358280:1")):
        target = {"kind": "dictionary", "trackId": "ja-zh-CN", "surface": label,
                  "sense": {"source": "tomoshi", "entry": entry}}
        result = browser.engine("editPersonalItem", {"target": target, "expectedVersion": 0,
                                "mutationId": f"favorite-{entry.replace(':', '-')}",
                                "action": "setFavorite", "favorite": True})
        if label == eat:
            browser.engine("editPersonalItem", {"target": target, "expectedVersion": result["version"],
                           "mutationId": "note-on-verb", "action": "saveNote", "text": "Verb note"})
    initial = browser.engine("listSavedItems", {"filter": "word"})
    assert initial["partsOfSpeech"] == ["noun", "verb"]

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0] + ':enabled');", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label)

    def shown(label):
        return browser.run("return document.body.innerText.includes(arguments[0]);", label) if web else label_point(browser, label)

    def words(expected, absent):
        return all(shown(word) for word in expected) and not any(shown(word) for word in absent)

    noun = CATALOG["review.classification.noun"]
    noun_button = '[data-personal="favorite-part"][data-favorite-part="noun"]'
    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "Favorites viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
        click('[data-favorite-part=""]', CATALOG["common.all"])
        wait_for(lambda: words([cat, name, eat], []), "all favorite words")
        tab_to(browser, web, noun_button, noun, exact=True, max_steps=36)
        browser.keys("\ue007")
        wait_for(lambda: words([cat, name], [eat]), "only noun favorites")
        wait_for(lambda: has_keyboard_focus(browser, web, noun_button, noun, exact=True), "keep focus on the noun filter")
        browser.screenshot(snapshots / f"{frontend}-favorite-word-filter-{layout}.png")

        click('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"])
        wait_for(lambda: shown("Verb note"), "notes are independent of the word filter")
        click('[data-personal="filter"][data-filter="word"]', CATALOG["practice.word_tab"])
        wait_for(lambda: words([cat, name], [eat]), "return to the selected word filter")
        click('[data-favorite-part="verb"]', CATALOG["review.classification.verb"])
        wait_for(lambda: words([eat], [cat, name]), "only verb favorites")

    assert browser.engine("listSavedItems", {"filter": "word"}) == initial
    print(f"{frontend}: Favorites filters saved parts of speech and keeps notes and keyboard focus", flush=True)


def check_element_filters(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    short = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    assert browser.engine("library")["packRevision"] >= 14
    lesson = browser.engine("open", short)["lesson"]
    keys = "".join(unit["keys"][0] for row in lesson["sentences"] for unit in row["units"] if unit["keys"])
    for sequence, key in enumerate(keys):
        browser.engine("input", {"selection": short, "sequence": sequence, "key": key})
    checkpoint = browser.engine("open", short)["checkpoint"]
    assert checkpoint["complete"]

    def seed(work, start, end=None):
        selection = browser.engine("beginWorkPortion", {
            "trackId": short["trackId"], "workId": work, "revision": 1, "start": start, "end": end or start + 1,
        })
        line = browser.engine("open", selection)["lesson"]["sentences"][0]
        key = next(unit["keys"][0][0] for unit in line["units"] if unit["keys"])
        assert not browser.engine("input", {"selection": selection, "sequence": 0, "key": key})["rejected"]
        return selection

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]) && !document.querySelector(arguments[0]).disabled;", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def found(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def select(selector, value, current, option):
        if web:
            wait_for(lambda: browser.run("""
                const [selector, value] = arguments;
                const element = document.querySelector(selector);
                if (!element || element.disabled ||
                    !Array.from(element.options).some(option => option.value === value)) return false;
                element.value = value;
                element.dispatchEvent(new Event('change', {bubbles: true}));
                return true;
            """, selector, value), option)
        else:
            def dropdown():
                if selector.startswith("#personal-order-"):
                    return label_point(browser, CATALOG["language_elements.order"])
                if selector.startswith("#personal-level-"):
                    return label_point(browser, CATALOG["language_elements.level"])
                group_label = CATALOG["language_elements.other_groups"]
                if selector == "#personal-other-word-group" and current != group_label:
                    # The selected group name can also appear on the word card.
                    return label_point(browser, group_label)
                return label_point(browser, current)
            def menu_option():
                state = browser.run("""
                    const items = Array.from(document.querySelectorAll('flt-semantics[role="menuitem"]'));
                    const item = items.find(item =>
                        (item.getAttribute('aria-label') || item.textContent || '').includes(arguments[0]));
                    const rect = item?.getBoundingClientRect();
                    return {open: !!document.querySelector('flt-semantics[role="menu"]') || items.length > 0,
                        point: rect?.width && rect.height
                            ? [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)]
                            : null};
                """, option)
                if not state["open"] and (opener := dropdown()):
                    browser.pointer(*opener)
                    time.sleep(.2)
                return state["point"]
            point = wait_for(menu_option, "Flutter menu option " + option)
            browser.pointer(*point)
            wait_for(lambda: browser.run('return !document.querySelector(\'flt-semantics[role="menuitem"]\');'),
                     "Flutter dropdown closed")

    def check_filter_layout(compact):
        scope_labels = [CATALOG["favorites.current_article"], CATALOG["favorites.studied_articles"]]
        control_labels = [
            CATALOG["language_elements.noun"], CATALOG["language_elements.other_groups"],
            CATALOG["language_elements.level"], CATALOG["language_elements.order"],
        ]
        if web:
            bounds = browser.run("""
                const pairs = ['.personal-scope button',
                    '.personal-element-filters :is(button, select)'].map(selector =>
                    [...document.querySelectorAll(selector)].map(node => {
                        const {top, height, left, right} = node.getBoundingClientRect();
                        return {top, height, left, right};
                    }));
                return {pairs, width: document.documentElement.clientWidth};
            """)
            scopes, controls = bounds["pairs"]
            assert len(scopes) == 2 and controls, bounds
            assert scopes[1]["right"] - scopes[0]["left"] < 210, scopes
            assert all(row["height"] >= 44 and 0 <= row["left"] < row["right"] <= bounds["width"]
                       for row in scopes + controls), bounds
            if not compact:
                centers = [row["top"] + row["height"] / 2 for row in controls]
                assert max(centers) - min(centers) <= 2, controls
        else:
            scope_points = [label_point(browser, label, button=True) for label in scope_labels]
            controls = [label_point(browser, label) for label in control_labels]
            assert all(scope_points) and all(controls), (scope_points, controls)
            assert abs(scope_points[1][0] - scope_points[0][0]) < 140, scope_points
            if not compact:
                assert max(point[1] for point in controls) - min(point[1] for point in controls) <= 4, controls

    def check_singleton(label, compact):
        if web:
            shown = browser.run("""
                const row = document.querySelector('[data-personal="choose"]');
                const detail = document.querySelector('.personal-detail .personal-card h2');
                return {row: !!row?.getClientRects().length, arrow: !!row?.querySelector('.personal-row-arrow'),
                    detail: detail?.textContent, count: document.querySelectorAll('[data-personal="choose"]').length};
            """)
            assert shown["count"] == 1 and shown["detail"] == label, shown
            assert shown["row"] is not compact and shown["arrow"], shown
        else:
            assert label_point(browser, label), label
            row = browser.run("""
                return [...document.querySelectorAll('flt-semantics[role="button"]')].some(node => {
                    const name = (node.getAttribute('aria-label') || node.textContent || '').trim();
                    return name.split(String.fromCharCode(10))[0] === arguments[0] && !!node.getClientRects().length;
                });
            """, label)
            assert row is not compact, (label, compact, row)

    def capture(view, singleton=None):
        time.sleep(.25)
        if view == "element-order":
            check_filter_layout(False)
        if singleton:
            check_singleton(singleton, False)
        browser.screenshot(snapshots / f"{frontend}-{view}-wide.png")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait language element filters")
            time.sleep(.4)
            if view == "element-order":
                check_filter_layout(True)
            if singleton:
                check_singleton(singleton, True)
            browser.screenshot(snapshots / f"{frontend}-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "wide language element filters")
            time.sleep(.2)

    def elements(kind, **filters):
        return browser.engine("listArticleElements", {"selection": short, "kind": kind, **filters})

    def first_word(label):
        if web:
            return browser.run("""
                const first = document.querySelector('[data-personal="choose"][data-index="0"] strong');
                return first?.textContent === arguments[0];
            """, label)
        first, second = label_point(browser, "名前"), label_point(browser, "猫")
        return first and second and (first[1] < second[1] if label == "名前" else second[1] < first[1])

    def selected_order(kind, value, label):
        if web:
            return browser.run("return document.querySelector(arguments[0])?.value === arguments[1];",
                               f"#personal-order-{kind}", value)
        return found(label)

    def all_studied_words(order):
        offset = 0
        rows = []
        while offset is not None:
            result = elements("word", scope="studied", order=order, offset=offset)
            assert len(result["choices"]) <= 40
            rows.extend(result["choices"])
            offset = result["next"]
        return rows

    def japanese_word_key(row):
        text = unicodedata.normalize("NFKC", (row.get("reading") or row["label"]).strip())
        return "".join(chr(ord(char) - 0x60) if "\u30a1" <= char <= "\u30f6" else char for char in text).lower()

    def curriculum(kind, name):
        row = next(row for row in elements(kind)["levelOptions"]
                   if row["source"] == "typologue-japanese-curriculum" and row["levelId"] == name)
        exact = {field: row[field] for field in ("source", "revision", "levelId", "status")}
        return exact, json.dumps(list(exact.values()), separators=(",", ":")), row["label"]["zh-CN"]

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click('[data-lesson="soseki-cat-opening"]', CHINESE["cat"])
    click('[data-action="personal-elements"]', CATALOG["review.language_elements"], button=False)
    verbal = seed("miyazawa-the-cat-office", 13)
    expression = seed("miyazawa-the-cat-office", 206)
    location = seed("soseki-i-am-a-cat", 2)

    all_levels = CATALOG["language_elements.all_levels"]
    foundations, word_level, foundations_label = curriculum("word", "foundations")
    reading, grammar_level, reading_label = curriculum("grammar", "reading")
    noun = '[data-personal="word-group"][data-word-group="noun"]'
    click(noun, CATALOG["language_elements.noun"])
    select("#personal-level-word", word_level, all_levels, foundations_label)
    nouns = elements("word", wordGroup="noun", level=foundations)["choices"]
    assert [row["label"] for row in nouns] == ["猫", "名前"], nouns
    assert elements("word", wordGroup="noun", level={**foundations, "status": "estimated"})["choices"] == []
    wait_for(lambda: first_word("猫") and found("名前"), "foundations nouns in source order")
    appearance = CATALOG["language_elements.order_appearance"]
    by_reading = CATALOG["language_elements.order_reading"]
    by_form = CATALOG["language_elements.order_form"]
    select("#personal-order-word", "form", appearance, by_reading)
    assert elements("word", wordGroup="noun", level=foundations, order="form")["choices"] == nouns[::-1]
    wait_for(lambda: first_word("名前") and found("猫"), "foundations nouns ordered by reading")
    capture("element-order")
    word = browser.engine("getPersonalItem", nouns[1]["target"])
    click('[data-personal="source"]', word["anchors"][0]["excerpt"], button=False)
    wait_for(lambda: found(CATALOG["review.article_source_sentence"]), "source of the reordered word")
    click('[data-personal="back"]', CATALOG["common.back"], button=False)
    wait_for(lambda: selected_order("word", "form", by_reading) and first_word("名前"), "order restored after source navigation")

    if browser.engine("library")["packRevision"] >= 22:
        levels = elements("word")["levelOptions"]
        assert {row["levelId"] for row in levels if row["source"] == "openjlpt"} == {"n1", "n2", "n3", "n4", "n5"}
        n5 = {"source": "openjlpt", "revision": 1, "levelId": "n5", "status": "estimated"}
        key = json.dumps(list(n5.values()), separators=(",", ":"))
        caption = f"JLPT N5 \u00b7 {CATALOG['review.classification.estimated']}"
        choices = elements("word", wordGroup="noun", level=n5, order="form")["choices"]
        assert {"\u732b", "\u540d\u524d"} <= {choice["label"] for choice in choices}
        cat = next(choice for choice in choices if choice["label"] == "\u732b")
        saved_view = browser.engine("getPersonalItem", cat["target"])
        assert any(row["locator"] == "vocab-n5.csv#cbbfc8cad6" for row in saved_view["snapshot"]["levelAssignments"])
        select("#personal-level-word", key, foundations_label, caption)
        wait_for(lambda: found("vocab-n5.csv") and found("OpenJLPT"), "estimated JLPT level with cited source")
        capture("jlpt-n5-elements")
        select("#personal-level-word", word_level, caption, foundations_label)
        wait_for(lambda: first_word("名前"), "restored curriculum level")

    tab = '[data-personal="filter"][data-filter="{}"]'
    click(tab.format("grammar"), CATALOG["practice.grammar_tab"])
    def grammar_defaults():
        levels = browser.run("""
            const level = document.querySelector('#personal-level-grammar');
            return level && !level.disabled && level.value === '' && level.selectedOptions[0].text === arguments[0];
        """, all_levels) if web else found(all_levels)
        return levels and selected_order("grammar", "appearance", appearance)

    wait_for(grammar_defaults,
             "grammar levels and independent default order")
    select("#personal-order-grammar", "form", appearance, by_form)
    select("#personal-level-grammar", grammar_level, all_levels, reading_label)
    grammar_choices = elements("grammar")["choices"]
    assert elements("grammar", order="form")["choices"] == sorted(grammar_choices, key=japanese_word_key)
    assert any(row["label"] == "である" for row in elements("grammar", level=reading, order="form")["choices"])
    wait_for(lambda: found("である"), "reading curriculum grammar")
    click(tab.format("word"), CATALOG["practice.word_tab"])
    wait_for(lambda: selected_order("word", "form", by_reading) and first_word("名前"), "independent saved word sort")
    if web:
        wait_for(lambda: browser.run("return document.querySelector('#personal-level-word')?.value === arguments[0];", word_level), "retained word level")
    else:
        wait_for(lambda: found(foundations_label), "retained word level")
    select("#personal-level-word", "", foundations_label, all_levels)

    other = "#personal-other-word-group"
    verbal_label = CATALOG["language_elements.verbal_noun"]
    select(other, "verbalNoun", CATALOG["language_elements.other_groups"], verbal_label)
    wait_for(lambda: found(CATALOG["review.no_words"]), "empty verbal nouns in this article")
    click('[data-personal="scope"][data-scope="studied"]', CATALOG["favorites.studied_articles"])
    wait_for(lambda: selected_order("word", "form", by_reading), "word order retained across scopes")
    words = elements("word", scope="studied", wordGroup="verbalNoun")["choices"]
    assert any(row["label"] == "勉強" and row["target"]["selection"] == verbal and
               row["target"]["sense"] == {"source": "tomoshi", "entry": "1512670:1"} for row in words), words
    wait_for(lambda: found("勉強"), "studied verbal noun")
    capture("element-filters")

    select(other, "locationExpression", verbal_label, CATALOG["language_elements.location_expression"])
    locations = elements("word", scope="studied", wordGroup="locationExpression")["choices"]
    assert any(row["target"]["selection"] == location and
               row["target"]["sense"] == {"source": "tomoshi", "entry": "1577140:1"} for row in locations), locations
    assert all(row["label"] != "どこ" for row in elements("word", scope="studied", wordGroup="demonstrative")["choices"])
    wait_for(lambda: found("どこ"), "studied location question word")

    click(tab.format("grammar"), CATALOG["practice.grammar_tab"])
    wait_for(lambda: selected_order("grammar", "form", by_form), "grammar order retained across tabs and scopes")
    if web:
        wait_for(lambda: browser.run("return document.querySelector('#personal-level-grammar')?.value === arguments[0];", grammar_level), "retained grammar level")
    else:
        wait_for(lambda: found(reading_label), "retained grammar level")
    fixed = '[data-personal="grammar-group"][data-grammar-group="fixed-expressions"]'
    click(fixed, CATALOG["language_elements.fixed_expressions"])
    assert elements("grammar", scope="studied", expressionsOnly=True, level=reading)["choices"] == []
    wait_for(lambda: found(CATALOG["favorites.no_elements"]), "empty fixed expressions at this level")
    select("#personal-level-grammar", "", reading_label, all_levels)
    expressions = elements("grammar", scope="studied", expressionsOnly=True)["choices"]
    assert any(row["label"] == "それでも" and row["target"]["selection"] == expression for row in expressions), expressions
    assert all(row["label"] != "である" for row in expressions), expressions
    wait_for(lambda: found("それでも"), "studied fixed expression")
    assert len(expressions) == 1, expressions
    capture("element-expressions", "\u305d\u308c\u3067\u3082")
    seed("miyazawa-the-cat-office", 0, 18)
    seed("soseki-i-am-a-cat", 0, 10)
    original_order = all_studied_words("appearance")
    assert len(original_order) > 40 and original_order[0]["target"]["selection"] == short
    assert original_order != sorted(original_order, key=japanese_word_key)
    assert all_studied_words("form") == sorted(original_order, key=japanese_word_key)
    assert browser.engine("open", short)["checkpoint"] == checkpoint
    print(f"{frontend}: verified group and level filters, independent ordering, global pagination, and pinned study sources", flush=True)


def check_studied_elements(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    short = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    expected = browser.engine("open", short)["lesson"]
    keys = "".join(unit["keys"][0] for line in expected["sentences"] for unit in line["units"] if unit["keys"])
    for sequence, key in enumerate(keys):
        browser.engine("input", {"selection": short, "sequence": sequence, "key": key})
    assert browser.engine("open", short)["checkpoint"]["complete"]
    def portion(work, end=1, start=0):
        selected = browser.engine("beginWorkPortion", {
            "trackId": short["trackId"], "workId": work, "revision": 1, "start": start, "end": end,
        })
        lesson = browser.engine("open", selected)["lesson"]
        key = lesson["sentences"][0]["units"][0]["keys"][0][0]
        assert not browser.engine("input", {"selection": selected, "sequence": 0, "key": key})["rejected"]
        return selected, lesson

    def click(selector, label, role=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]) && !document.querySelector(arguments[0]).disabled;", selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=role)

    def found(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def scroll_detail(amount):
        browser.run("""
            const x = Math.round(innerWidth * .75), y = Math.round(innerHeight * .75);
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: arguments[0], bubbles: true, composed: true, cancelable: true,
            }));
        """, amount)

    def capture(view, portrait_status=None):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{view}-wide.png")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait studied elements")
            if portrait_status:
                if web:
                    browser.run("""
                        const status = [...document.querySelectorAll('[role="status"]')]
                            .find(node => node.textContent === arguments[0]);
                        status.scrollIntoView({block: 'center'});
                    """, portrait_status)
                else:
                    def visible_status():
                        point = label_point(browser, portrait_status)
                        if point and point[1] < 590:
                            return point
                        scroll_detail(200)
                    wait_for(visible_status, "coverage status in portrait")
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "wide studied elements")

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click('[data-lesson="soseki-cat-opening"]', CHINESE["cat"])
    click('[data-action="personal-elements"]', CATALOG["review.language_elements"], role=False)
    cat, _ = portion("soseki-i-am-a-cat")
    office_selection, office = portion("miyazawa-the-cat-office", end=11)
    word = next(word for word in browser.engine("reviewVocabulary", cat) if word["sense"]["headword"] == "\u732b")
    sentence, unit = word["occurrences"][0]
    target = {"kind": "word", "selection": cat, "sentence": sentence, "unit": unit,
              "sense": {"source": word["sense"]["source"], "entry": word["sense"]["entry"]}}
    assert browser.engine("editPersonalItem", {"target": target, "action": "setFavorite", "favorite": True,
                  "expectedVersion": 0, "mutationId": "favorite-observed-cat"})["favorite"]
    words = {"selection": short, "kind": "word"}
    noun = '[data-personal="word-group"][data-word-group="noun"]'
    demonstrative = '[data-personal="word-group"][data-word-group="demonstrative"]'
    click(noun, CATALOG["language_elements.noun"])
    if browser.engine("library")["packRevision"] >= 13:
        nouns = browser.engine("listArticleElements", {**words, "wordGroup": "noun"})["choices"]
        assert any(row["label"] == "\u732b" for row in nouns), nouns
        assert all(row["label"] != "\u306f" for row in nouns), nouns
        wait_for(lambda: found("\u732b"), "published noun group")
    click(demonstrative, CATALOG["language_elements.demonstrative"])
    wait_for(lambda: found(CATALOG["review.no_words"]), "empty article demonstrative group")
    click('[data-personal="scope"][data-scope="studied"]', CATALOG["favorites.studied_articles"])
    here = "\u3053\u3053"
    exact = {"source": "tomoshi", "entry": "1288810:1"}
    demonstratives = {**words, "scope": "studied", "wordGroup": "demonstrative"}
    group = browser.engine("listArticleElements", demonstratives)["choices"]
    assert group and group[0]["target"]["sense"] == exact, group
    assert group[0]["target"]["selection"] == office_selection
    assert group[0]["target"]["sentence"] == 1
    assert browser.engine("listArticleElements", {**demonstratives, "offset": 1})["choices"] == group[1:]
    wait_for(lambda: found(here), "word group retained across scopes")
    source = browser.engine("getPersonalItem", group[0]["target"])
    links = browser.engine("listLexicalRelations", source["lexicalSeed"])["links"]
    relatives = [link for link in links if link["kind"] == "demonstrativeContrast"]
    assert [link["relatedSense"]["entry"] for link in relatives] == ["1006670:1", "1000320:1"], links
    edition = "Irodori Starter (A1), Grammar Notes"
    there, distant = [link["relatedSense"]["headword"] for link in relatives]
    related_selector = '[data-personal="lexical-related"][data-lexical-kind="demonstrativeContrast"]'
    wait_for(lambda: found(CATALOG["language_elements.related_expressions"]), "related demonstratives")
    capture("element-word-group")
    click('[data-personal="source"]', office["sentences"][1]["text"], role=False)
    wait_for(lambda: found(CATALOG["review.article_source_sentence"]) and found(here), "demonstrative source")
    click('[data-personal="back"]', CATALOG["common.back"], role=False)
    wait_for(lambda: found(here) and found(CATALOG["language_elements.demonstrative"]), "return to demonstrative group")
    assert not relationship_graph_shown(browser, frontend, here)
    click('[data-personal="relation-layout"][data-layout="graph"]', CATALOG["language_elements.relationship_graph"], role=False)
    wait_for(lambda: relationship_graph_shown(browser, frontend, here), "graph of the selected demonstrative")
    capture_relationship_graph(browser, frontend, snapshots, "word-relation-graph", widescreen_only)
    graph_node = f'.personal-relation-graph {related_selector}'
    if web:
        index = browser.run("""
            return [...document.querySelectorAll(arguments[0])].find(button =>
                button.querySelector('strong')?.textContent === arguments[1])?.dataset.index;
        """, graph_node, there)
        assert index is not None
        graph_node += f'[data-index="{index}"]'
    back = '[data-personal="back"]'
    back_label = CATALOG["common.back"]
    list_toggle = '[data-personal="relation-layout"][data-layout="list"]'
    relation_label = f"{there}\n{CATALOG['lexical_relations.demonstrativeContrast']}"

    def relation_viewport(portrait):
        size = (390, 740) if portrait else (1320, 880)
        browser.size(*size)
        wait_for(lambda: browser.run("return innerWidth === arguments[0]", size[0]), "related word viewport")
        if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
            focus_x11_window(*size)
            wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in the resized word view')

    def result_list_scroll(prepare=False):
        return browser.run("""
            const [web, prepare] = arguments;
            const list = web ? document.querySelector('.personal-list-scroll')
                : [...document.querySelectorAll('flt-semantics:has(> flt-semantics-scroll-overflow)')]
                    .find(node => Math.abs(node.getBoundingClientRect().height - 300) <= 1);
            if (!list) return null;
            if (prepare && list.scrollTop === 0) {
                if (web) list.scrollTop = 65;
                else {
                    const box = list.getBoundingClientRect();
                    const x = Math.round(box.left + box.width / 2), y = Math.round(box.top + 40);
                    if (y >= 0 && y < innerHeight - 56) {
                        document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                            clientX: x, clientY: y, deltaY: 65, bubbles: true, composed: true, cancelable: true,
                        }));
                    }
                }
            }
            return list.scrollTop;
        """, web, prepare)

    def scroll_word_detail(delta):
        browser.run("""
            const [web, delta] = arguments;
            if (web) window.scrollBy(0, delta);
            else {
                const x = innerWidth < 768 ? 5 : 190;
                document.elementFromPoint(x, 400)?.dispatchEvent(new WheelEvent('wheel', {
                    clientX: x, clientY: 400, deltaY: delta, bubbles: true, composed: true, cancelable: true,
                }));
            }
        """, web, delta)

    def show_result_list():
        scroll_word_detail(-1800)
        if not web:
            wait_for(lambda: label_point(browser, CATALOG["review.language_elements"]),
                     "top of Language Elements")
            scroll_word_detail(110)
        wait_for(lambda: result_list_scroll() is not None, "independently scrollable portrait result list")

    for layout in (["wide"] if widescreen_only else ["wide", "portrait", "resized"]):
        relation_viewport(layout == "portrait")
        tab_to(browser, web, graph_node, relation_label, exact=True, max_steps=60)
        list_position = None
        if layout == "portrait":
            show_result_list()
            previous_list_position = None

            def settled_result_list_scroll():
                nonlocal previous_list_position
                current = result_list_scroll(prepare=True)
                settled = current if current and current == previous_list_position else None
                previous_list_position = current
                return settled

            list_position = wait_for(settled_result_list_scroll, "scroll the portrait result list")
            scroll_word_detail(1800)
            wait_for(lambda: has_keyboard_focus(browser, web, graph_node, relation_label, exact=True),
                     "graph node remains focused while scrolling the result list")
        visible_top = 580 if layout == "portrait" else 780

        def reveal_focused_node():
            top = focused_top(browser)
            if 0 <= top < visible_top:
                return True
            scroll_word_detail(260 if top >= visible_top else -260)
            return False

        wait_for(reveal_focused_node, "focused graph node is in view")
        previous = focused_top(browser)
        browser.keys('\ue007')
        wait_for(lambda: has_keyboard_focus(browser, web, back, back_label, exact=True),
                 "Back focuses in linked Word Detail")
        wait_for(lambda: relationship_graph_shown(browser, frontend, there), "linked word inherits the opening view")
        tab_to(browser, web, list_toggle, CATALOG["language_elements.relationship_list"], exact=True)
        browser.keys('\ue007')
        wait_for(lambda: not relationship_graph_shown(browser, frontend, there), "linked word changes to list")
        if layout == "resized":
            relation_viewport(True)
        tab_to(browser, web, back, back_label, reverse=True, exact=True)
        browser.keys('\ue007')
        wait_for(lambda: relationship_graph_shown(browser, frontend, here) and
                 has_keyboard_focus(browser, web, graph_node, relation_label, exact=True),
                 "return to the exact graph node")
        if layout == "resized":
            wait_for(lambda: 0 <= focused_top(browser) < 640, "same graph node revealed in portrait")
        else:
            wait_for(lambda: abs(focused_top(browser) - previous) <= 3, "return to the same graph reading position")
        browser.screenshot(snapshots / f"{frontend}-word-relation-return-{layout}.png")
        if layout == "portrait":
            show_result_list()
            restored = result_list_scroll()
            assert restored is not None and abs(restored - list_position) <= 2, (list_position, restored)
    if not widescreen_only:
        relation_viewport(False)
    click(related_selector, there, role=False)
    wait_for(lambda: found(edition), "related word and relation provenance")
    related = relatives[0]["relatedSense"]
    related_target = {"kind": "dictionary", "trackId": short["trackId"], "origin": office_selection,
                      "sense": {"source": related["source"], "entry": related["entry"]}, "surface": there}
    dictionary = browser.engine("getPersonalItem", related_target)
    assert dictionary["anchors"] == []
    wait_for(lambda: found(dictionary["snapshot"]["gloss"]), "exact localized dictionary gloss")
    if dictionary.get("canSpeakWord"):
        audio = browser.engine("speakPersonalWord", related_target)
        assert audio.startswith("data:audio/wav;base64,"), audio[:30]
    capture("related-word")
    if web:
        click('[data-personal="favorite"]', CATALOG["favorites.save"])
    else:
        def word_bookmark():
            return browser.run('''
                const button = [...document.querySelectorAll('flt-semantics[role=button]')].find(node =>
                    (node.getAttribute('aria-label') || node.textContent || '').trim() === arguments[0]
                    && node.getBoundingClientRect().left > 200);
                if (!button) return null;
                const rect = button.getBoundingClientRect();
                return [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)];
            ''', CATALOG["favorites.save"])
        browser.pointer(*wait_for(word_bookmark, "catalog word bookmark"))
    saved_target = {"kind": "saved", "id": dictionary["id"]}
    wait_for(lambda: browser.engine("getPersonalItem", saved_target)["favorite"], "anchorless favorite saved")
    if web:
        wait_for(lambda: browser.run('''
            return !!document.querySelector('[data-personal="favorite"][aria-pressed="true"]:enabled');
        '''), "bookmark reflects the new favorite")
    else:
        wait_for(lambda: browser.run("""
            return [...document.querySelectorAll('flt-semantics[role=button][flt-tappable]')].some(node =>
                (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0]);
        """, CATALOG["favorites.edit_note"]), 'note action is ready after bookmarking')
    click('[data-personal="note"]', CATALOG["favorites.edit_note"])
    wait_for(lambda: found(CATALOG["favorites.save_note"]), "catalog note editor")
    assert not found(CATALOG["favorites.note_on_occurrence"])
    if web:
        browser.click("#personal-note")
    else:
        flutter_click(browser, CATALOG["favorites.notes"])
    note = "Compare this word with the listener's position."
    browser.keys(note)
    tab_to(browser, web, '[data-personal="save-note"]', CATALOG["favorites.save_note"])
    browser.keys('\ue007')
    wait_for(lambda: found(note) and found(edition), "return from the catalog note editor")
    saved = browser.engine("getPersonalItem", saved_target)
    assert saved["anchors"] == [] and saved["notes"][0]["anchorId"] is None
    assert saved["notes"][0]["text"] == note
    distant_selection, distant_lesson = portion("miyazawa-the-cat-office", start=36, end=37)
    distant_source = distant_lesson["sentences"][0]["text"]
    if web:
        index = browser.run('''
            const buttons = [...document.querySelectorAll(arguments[0])];
            const button = buttons.find(item => item.querySelector('strong')?.textContent === arguments[1]);
            return button?.dataset.index ?? null;
        ''', related_selector, distant)
        assert index is not None
        selector = f'{related_selector}[data-index="{int(index)}"]'
    else:
        selector = related_selector
    click(selector, distant, role=False)
    wait_for(lambda: found(relatives[1]["relatedSense"]["gloss"]), "second related word")
    click('[data-personal="studied-source"]', distant_source, role=False)
    wait_for(lambda: found(CATALOG["review.article_source_sentence"]) and found(distant_source),
             "related word in another studied portion")
    click('[data-personal="back"]', CATALOG["common.back"], role=False)
    wait_for(lambda: found(relatives[1]["relatedSense"]["gloss"]) and found(edition), "return from linked word source")
    click('[data-personal="back"]', CATALOG["common.back"], role=False)
    wait_for(lambda: found(note) and found(edition), "return to previous related word and saved note")
    click('[data-personal="back"]', CATALOG["common.back"], role=False)
    wait_for(lambda: found(CATALOG["language_elements.demonstrative"]) and found(here), "return to filtered word list")
    wait_for(lambda: relationship_graph_shown(browser, frontend, here), "return to the word graph")
    click('[data-personal="relation-layout"][data-layout="list"]', CATALOG["language_elements.relationship_list"], role=False)
    wait_for(lambda: not relationship_graph_shown(browser, frontend, here), "return to the word relation list")
    click('[data-personal="word-group"][data-word-group="all"]', CATALOG["language_elements.all_words"])
    choices = browser.engine("listArticleElements", {"selection": short, "kind": "word", "scope": "studied"})["choices"]
    other_word = next(choice["label"] for choice in choices if choice["target"]["selection"] == office_selection)
    wait_for(lambda: found(other_word), "studied vocabulary from the other source")
    click('[data-personal="filter"][data-filter="sentence"]', CATALOG["practice.sentence_tab"])
    office_first = office["sentences"][0]["text"]
    wait_for(lambda: found(office_first), "sentence from another studied article")
    capture("studied-elements")
    office_cleanup = {"tier": "clear", "articleId": "miyazawa-the-cat-office"}
    estimate = browser.engine("estimateAnalysisCleanup", office_cleanup)
    browser.engine("trimArticleAnalysis", {
        **office_cleanup, "expectedGeneration": estimate["generation"], "mutationId": "clear-studied-elements",
    })
    click('[data-personal="filter"][data-filter="word"]', CATALOG["practice.word_tab"])
    partial = CATALOG["language_elements.coverage_partial"]
    wait_for(lambda: found(partial), "studied element coverage")
    capture("studied-elements-partial")
    for selection in (office_selection, distant_selection):
        restored = browser.engine("listArticleElements", {"selection": selection, "kind": "word"})
        assert restored["omittedSources"] == 0
    click('[data-personal="back"]', CATALOG["common.back"], role=False)
    wait_for(lambda: found(CATALOG["review.title"]), "return from studied elements to passage review")
    click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
    wait_for(lambda: found(note) and found(there), "catalog word and note in Favorites")
    capture("saved-catalog-word")
    assert not relationship_graph_shown(browser, frontend, there)
    click('[data-personal="relation-layout"][data-layout="graph"]', CATALOG["language_elements.relationship_graph"], role=False)
    wait_for(lambda: relationship_graph_shown(browser, frontend, there), "graph from the saved catalog word")
    click('[data-personal="relation-layout"][data-layout="list"]', CATALOG["language_elements.relationship_list"], role=False)
    if saved.get("canSpeakWord"):
        audio = browser.engine("speakPersonalWord", saved_target)
        assert audio.startswith("data:audio/wav;base64,"), audio[:30]
    click('[data-personal="favorite"]', CATALOG["favorites.remove"])
    wait_for(lambda: not browser.engine("getPersonalItem", saved_target)["favorite"], "catalog word unfavorited")
    wait_for(lambda: found(CATALOG["favorites.other_studied_articles"]), "remaining favorite is selected")
    click('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"])
    wait_for(lambda: found(note), "catalog note stays after unfavoriting")
    click('[data-personal="filter"][data-filter="word"]', CATALOG["practice.word_tab"])
    wait_for(lambda: found(CATALOG["favorites.other_studied_articles"]), "observed source heading")
    wait_for(lambda: found(CATALOG["favorites.possible_sense"]), "ambiguous dictionary match labeled")
    wait_for(lambda: found(office_first), "verified saved word from the other studied article")
    capture("studied-occurrences")
    if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
        focus_x11_window(1320, 880)
        wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in cross-article favorites')
    studied_source = '[data-personal="studied-source"]'
    if web:
        index = browser.run("""
            return [...document.querySelectorAll(arguments[0])].find(node =>
                node.querySelector('span')?.textContent === arguments[1])?.dataset.index;
        """, studied_source, office_first)
        assert index is not None
        studied_source += f'[data-index="{int(index)}"]'
    personal_source_keys(browser, web, studied_source, office_first, office_first)
    fixture_title = "猫の用例"
    extra = browser.engine("importArticle", {
        "requestId": "study-occurrence-pagination", "language": "ja", "title": fixture_title,
        "source": {"kind": "text", "text": "\n".join(["猫である。"] * 10)},
    })
    selection = extra["selection"]
    lesson = browser.engine("open", selection)["lesson"]
    key = lesson["sentences"][0]["units"][0]["keys"][0][0]
    assert not browser.engine("input", {"selection": selection, "sequence": 0, "key": key})["rejected"]
    click('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"])
    wait_for(lambda: found(note), "reload the Favorites list in Notes")
    click('[data-personal="filter"][data-filter="word"]', CATALOG["practice.word_tab"])
    favorite_before = browser.engine("getPersonalItem", target)
    occurrence_request = {"target": {"kind": "saved", "id": favorite_before["id"]}}
    before = browser.engine("listPersonalOccurrences", occurrence_request)
    assert before["next"] and fixture_title in [row["anchor"]["title"] for row in before["items"]], before
    wait_for(lambda: found(fixture_title), "first page includes the second article")
    cleanup = {"tier": "clear", "articleId": extra["articleId"]}
    estimate = browser.engine("estimateAnalysisCleanup", cleanup)
    browser.engine("trimArticleAnalysis", {
        **cleanup, "expectedGeneration": estimate["generation"], "mutationId": "clear-viewed-occurrences",
    })
    after = browser.engine("listPersonalOccurrences", occurrence_request)
    assert after["coverage"] == "partial" and after["omittedSources"] == 1, after
    more = CATALOG["favorites.more_sources"]
    if web:
        click('[data-personal="more-occurrences"]', more)
    else:
        def find_more():
            point = label_point(browser, more, button=True)
            if point:
                return point
            scroll_detail(260)
        browser.pointer(*wait_for(find_more, "Flutter next occurrence page"))
    wait_for(lambda: found(partial) and not found(fixture_title),
             "stale occurrence page replaced with current coverage")
    assert found(office_first)
    assert browser.engine("getPersonalItem", target) == favorite_before
    capture("studied-occurrences-partial", portrait_status=partial)
    cross_article = CATALOG["settings.cross_article_review"]

    def set_cross_article(enabled):
        click('[data-action="nav-settings"]', CATALOG["nav.settings"])
        click('[data-action="analysis-settings"]', CATALOG["settings.analysis"], role=False)
        click('label:has(#pref-cross-article-review)', cross_article, role=False)
        wait_for(lambda: browser.engine("library")["canReviewAcrossArticles"] == enabled,
                 "committed cross-article review setting")
        if web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector('#pref-cross-article-review');
                return control?.checked === arguments[0] && !control.disabled;
            """, enabled), "settled review switch")
        else:
            wait_for(lambda: found(cross_article), "review switch in Article analysis")

    set_cross_article(False)
    capture("cross-article-review-off")
    click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
    wait_for(lambda: found(CATALOG["review.source_articles"]), "saved source available with cross-article review off")
    assert not found(CATALOG["favorites.other_studied_articles"])
    assert browser.engine("getPersonalItem", target) == favorite_before
    click('[data-personal="filter"][data-filter="notes"]', CATALOG["favorites.notes"])
    wait_for(lambda: found(note), "saved note available with cross-article review off")
    set_cross_article(True)
    click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
    wait_for(lambda: found(office_first) and found(partial), "retained studied links after enabling review")
    print(f"{frontend}: word groups, related words, durable favorites, and stale occurrence pagination", flush=True)


def check_extended_lexical_relations(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    assert browser.engine("library")["packRevision"] >= 15
    passage = browser.engine("beginWorkPortion", {
        "trackId": "ja-en", "workId": "miyazawa-the-cat-office", "revision": 1, "start": 36, "end": 37,
    })
    japanese = browser.engine("open", passage)["lesson"]["sentences"][0]["text"]

    def click(selector, label, button=True, scroll=False):
        if web:
            wait_for(lambda: browser.run("const e=document.querySelector(arguments[0]);return !!e && !e.disabled;", selector), label)
            if scroll:
                browser.run("document.querySelector(arguments[0]).scrollIntoView({block:'center'});", selector)
            browser.click(selector)
        else:
            def position():
                found = label_point(browser, label, button=button)
                if found or not scroll:
                    return found
                browser.run("""
                    const x = Math.round(innerWidth * .44), y = Math.round(innerHeight * .7);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 230, bubbles: true, cancelable: true,
                    }));
                """)
            browser.pointer(*wait_for(position, "Flutter control " + label))

    examples = [
        ("ja", "en", "The Cat Office: Aozora excerpt", japanese, "jmdict",
         "\u3042\u305d\u3053", "1000320:1", "crossReference", "\u3069\u3053", "1577140:1",
         "JMdict 2026-11-30", "xref[1]"),
        ("ko", "zh-CN", "Korean Basic Dictionary: age", "\ube44\uc2b7\ud55c \ub098\uc774.", "krdict",
         "\ub098\uc774", "60486:1", "honorificForm", "\uc5f0\uc138", "14018:1",
         "KRDict 2026-11-19", "SenseRelation[2]"),
    ]
    for (language, reference, title, text, source, label, entry, kind, linked, target, edition, locator) in examples:
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768;"), "wide Word Detail viewport")
        article = browser.engine("importArticle", {
            "requestId": f"extended-lexical-{language}", "language": language, "title": title,
            "source": {"kind": "text", "text": text},
        })
        selection = {**article["selection"], "trackId": f"{language}-{reference}"}
        lesson = browser.engine("open", selection)["lesson"]
        keys = ''.join(unit["keys"][0] for line in lesson["sentences"] for unit in line["units"] if unit["keys"])
        for sequence, key in enumerate(keys):
            reply = browser.engine("input", {"selection": selection, "sequence": sequence, "key": key})
            assert not reply["rejected"], reply
        checkpoint = reply["checkpoint"]
        assert checkpoint["complete"]
        settings = browser.engine("getStudyPreferences", {"language": language})
        order = list(dict.fromkeys(settings["referenceLanguages"] + [reference]))
        browser.engine("updateStudyPreferences", {
            "scope": "shared", "expectedVersion": settings["version"],
            "changes": {"referenceLanguages": order, "profileReferences": {language: [reference]}},
        })
        browser.run("""
            const target = arguments[0];
            const saved = JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}');
            saved.target = target;
            localStorage.setItem('study-preferences-v1', JSON.stringify(saved));
            setTimeout(() => location.reload(), 80);
        """, language)
        time.sleep(.35)
        click('[data-action="nav-practice"]', CATALOG["nav.practice"])
        click(f'[data-lesson="{selection["lessonId"]}"]', title)
        click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
        words = browser.engine("reviewVocabulary", selection)
        item = next(item for item in words if item["sense"]["source"] == source and item["sense"]["entry"] == entry)
        word_label = CATALOG["a11y.view_item"].format(item=label)
        if web:
            click(f'[data-action="review-word-detail"][data-word-id="{item["id"]}"]', word_label, scroll=True)
        else:
            def word_sense_arrow():
                point = browser.run("""
                    const [gloss, accessibleName] = arguments;
                    const visible = [...document.querySelectorAll('flt-semantics[role="button"]')].map(node => ({
                        name: (node.getAttribute('aria-label') || node.textContent).trim(),
                        box: node.getBoundingClientRect(),
                    })).filter(({box}) => box.width > 0 && box.top >= 0 && box.bottom <= innerHeight);
                    const row = visible.find(({name}) => name.split(String.fromCharCode(10)).includes(gloss));
                    const arrow = row && visible.find(({name, box}) => name === accessibleName &&
                        box.y + box.height / 2 >= row.box.top && box.y + box.height / 2 <= row.box.bottom);
                    return arrow ? [Math.round(arrow.box.x + arrow.box.width / 2), Math.round(arrow.box.y + arrow.box.height / 2)] : null;
                """, item["sense"]["gloss"], word_label)
                if point:
                    return point
                browser.run("""
                    const x = Math.round(innerWidth * .44), y = Math.round(innerHeight * .7);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 230, bubbles: true, cancelable: true,
                    }));
                """)
            browser.pointer(*wait_for(word_sense_arrow, "open the exact dictionary sense"))
        links = browser.engine("listLexicalRelations", {
            "trackId": selection["trackId"], "surface": label, "sense": {"source": source, "entry": entry},
        })["links"]
        relation = next(link for link in links if link["kind"] == kind and link["relatedSense"]["entry"] == target)
        assert relation["evidence"]["locator"] == locator and relation["evidence"]["edition"] == edition
        assert relation["relatedSense"]["headword"] == linked
        target_label = CATALOG["a11y.view_item"].format(item=linked)
        opener = f'[data-lexical-kind="{kind}"] [data-action="review-lexical-word"][aria-label="{target_label}"]'
        layouts = [(1320, 880, "wide")]
        if not widescreen_only:
            layouts.append((430, 920, "portrait"))
        for width, height, layout in layouts:
            browser.size(width, height)
            wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "lexical link viewport")
            if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
                focus_x11_window(width, height)
            tab_to(browser, web, opener, target_label, max_steps=36)
            time.sleep(.25)
            top = focused_top(browser)
            browser.keys("\ue007")
            if web:
                wait_for(lambda: browser.run("""
                    const evidence = document.querySelector('[data-lexical-evidence]');
                    return document.querySelector('.personal-card .personal-form h2')?.textContent.trim() === arguments[0] &&
                           evidence?.textContent.includes(arguments[1]) && evidence.textContent.includes(arguments[2]);
                """, linked, edition, locator), "opened word and exact relation evidence")
            else:
                wait_for(lambda: all(label_point(browser, value) for value in (linked, locator, edition)),
                         "opened word and exact relation evidence")
            wait_for(lambda: has_keyboard_focus(browser, web, '[data-personal="back"]', CATALOG["common.back"], exact=True),
                     "linked Word Detail focuses Back")
            time.sleep(.25)
            browser.screenshot(snapshots / f"{frontend}-lexical-{language}-relation-{layout}.png")
            browser.keys("\ue007")
            wait_for(lambda: has_keyboard_focus(browser, web, opener, target_label)
                     and abs(focused_top(browser) - top) <= 3, "Back restores the exact dictionary link and its reading position")
        assert browser.engine("open", selection)["checkpoint"] == checkpoint
    print(f"{frontend}: followed exact JMdict and KRDict word senses and restored the original review", flush=True)


def check_related_expressions(browser, frontend, snapshots, widescreen_only, suggestion_trace):
    web = frontend == "web"
    title = "Catalog constructions"
    text = "\u732b\u3067\u3042\u308b\u3002\u9ce5\u3067\u3059\u3002\u8d70\u308a\u307e\u3059\u3002"
    article = browser.engine("importArticle", {"requestId": "related-grammar-ui", "language": "ja",
        "title": title, "source": {"kind": "text", "text": text}})
    selected = article["selection"]
    selected["trackId"] = "ja-zh-CN"
    lesson = browser.engine("open", selected)["lesson"]
    keys = "".join(unit["keys"][0] for line in lesson["sentences"] for unit in line["units"] if unit["keys"])
    for sequence, key in enumerate(keys):
        browser.engine("input", {"selection": selected, "sequence": sequence, "key": key})
    assert browser.engine("open", selected)["checkpoint"]["complete"]

    def found(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def click(selector, label, role=True):
        if web:
            wait_for(lambda: browser.run("const e=document.querySelector(arguments[0]);return !!e && !e.disabled;", selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=role)

    def capture(view, portrait):
        time.sleep(.24)
        browser.screenshot(snapshots / f"{frontend}-{view}-wide.png")
        if portrait and not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait related expression")
            time.sleep(.24)
            browser.screenshot(snapshots / f"{frontend}-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "wide related expression")

    back = '[data-personal="back"]'
    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    click(f'[data-lesson="{selected["lessonId"]}"]', title)
    click('[data-action="personal-elements"]', CATALOG["review.language_elements"], role=False)
    wait_for(lambda: found(CATALOG["review.source_articles"]), "initial article elements loaded")
    click('[data-personal="filter"][data-filter="grammar"]', CATALOG["practice.grammar_tab"])
    wait_for(lambda: found(CATALOG["language_elements.related_expressions"]), "curated grammar links")
    capture("related-list", False)
    register = CATALOG["language_elements.relation.registerContrast"]
    first_link = '[data-personal="related"][data-index="0"]'
    tab_to(browser, web, first_link, register)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, back, CATALOG["common.back"], exact=True),
             "Back focuses in the linked construction")
    provenance = "Typologue Grammar Relationships, edition 1"
    wait_for(lambda: found(provenance), "relationship provenance")
    capture("related-construction", True)
    expected = lesson["sentences"][1]["text"]
    if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
        focus_x11_window(1320, 880)
        wait_for(lambda: browser.run('return document.hasFocus();'), 'input focus in the related construction')
    def check_related_span():
        if web:
            assert browser.run("return document.querySelector('.personal-highlight strong')?.textContent;") == "\u3067\u3059"

    personal_source_keys(browser, web, '[data-personal="related-source"]', expected, expected, check_related_span)
    wait_for(lambda: found(provenance), "return to related construction")
    root = "\u3067\u3059"
    click('[data-personal="relation-layout"][data-layout="graph"]', CATALOG["language_elements.relationship_graph"], role=False)
    wait_for(lambda: relationship_graph_shown(browser, frontend, root), "graph of the selected construction")
    capture_relationship_graph(browser, frontend, snapshots, "grammar-relation-graph", widescreen_only)
    predicate = CATALOG["language_elements.relation.predicateContrast"]
    predicate_selector = '.personal-relation-graph [data-personal="related"][data-index="1"]'
    tab_to(browser, web, predicate_selector, predicate)
    previous = focused_top(browser)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, back, CATALOG["common.back"], exact=True),
             "Back focuses in the second linked construction")
    wait_for(lambda: found("\u8d70\u308a\u307e\u3059\u3002"), "second related construction source")
    tab_to(browser, web, back, CATALOG["common.back"], reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, predicate_selector, predicate), "focus restored to the grammar graph node")
    assert abs(focused_top(browser) - previous) <= 3
    wait_for(lambda: found("\u9ce5\u3067\u3059\u3002"), "return to first related construction")
    assert relationship_graph_shown(browser, frontend, root)
    tab_to(browser, web, back, CATALOG["common.back"], reverse=True)
    browser.keys('\ue007')
    wait_for(lambda: found(CATALOG["review.language_elements"]), "return to originating element")
    wait_for(lambda: has_keyboard_focus(browser, web, first_link, register), "focus restored to the original grammar link")
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, back, CATALOG["common.back"], exact=True)
             and found(provenance), "reopen the first linked construction")
    assert not relationship_graph_shown(browser, frontend, root)
    browser.keys('\ue007')
    wait_for(lambda: has_keyboard_focus(browser, web, first_link, register), "return from the linked construction again")
    assert not suggestion_trace.exists()
    suggestion_label = CATALOG["language_elements.find_suggestions"]
    suggestion_section = CATALOG["language_elements.suggestions"]
    suggestion_kind = CATALOG["language_elements.comparison.usage"]
    tab_to(browser, web, '[data-personal="grammar-suggestions"]', suggestion_label)
    browser.keys('\ue007')
    wait_for(lambda: found(suggestion_section) and found(suggestion_kind), "local grammar suggestions")
    assert found(CATALOG["language_elements.relation.registerContrast"])
    expected = lesson["sentences"][2]["text"]
    if web:
        browser.run("""
            document.querySelector('[data-personal="suggestion-source"]').scrollIntoView({block:'nearest'});
        """)
    capture("grammar-suggestions", False)
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait grammar suggestions")
        time.sleep(.3)
        if web:
            browser.run("document.querySelector('[data-personal=\"suggestion-source\"]').scrollIntoView({block:'center'});")
        else:
            for _ in range(5):
                browser.run("""
                    const x = Math.round(innerWidth * .92), y = Math.round(innerHeight * .75);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 330, bubbles: true, composed: true, cancelable: true,
                    }));
                """)
                time.sleep(.09)
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-grammar-suggestions-portrait.png")
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "wide grammar suggestions")
        time.sleep(.25)
    click('[data-personal="suggestion-source"]', suggestion_kind, role=False)
    wait_for(lambda: found(CATALOG["review.article_source_sentence"]) and found(expected), "suggestion opens exact original sentence")
    click(back, CATALOG["common.back"], role=False)
    wait_for(lambda: found(suggestion_kind), "return to the suggestion")
    trace = [json.loads(line) for line in suggestion_trace.read_text().splitlines()]
    assert len(trace) == 1 and trace[0]["selected"]["identity"] == "ja.copula-de-aru", trace
    assert [candidate["identity"] for candidate in trace[0]["candidates"]] == ["ja.polite-masu"], trace
    print(f"{frontend}: curated grammar, explicit local suggestions, and exact original sentences", flush=True)


def check_published_related_expressions(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    assert browser.engine("library")["packRevision"] >= 16

    def found(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def click(selector, label, button=False, scroll=False):
        if web:
            wait_for(lambda: browser.run("""
                const control = document.querySelector(arguments[0]);
                return control?.getClientRects().length && !control.disabled;
            """, selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            def reveal():
                point = label_point(browser, label, button=button)
                if point or not scroll:
                    return point
                browser.run("""
                    const x = Math.round(innerWidth * .66), y = Math.round(innerHeight * .72);
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        clientX: x, clientY: y, deltaY: 200, bubbles: true, cancelable: true,
                    }));
                """)
            browser.pointer(*wait_for(reveal, "Flutter control " + label))

    def capture(view):
        time.sleep(.24)
        browser.screenshot(snapshots / f"{frontend}-{view}-wide.png")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768;"), "portrait published expressions")
            time.sleep(.3)
            browser.screenshot(snapshots / f"{frontend}-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768;"), "wide published expressions")

    def import_studied(language, title, source):
        separator = "" if language == "ja" else " "
        article = browser.engine("importArticle", {
            "requestId": f"published-expressions-{language}", "language": language,
            "title": title, "source": {"kind": "text", "text": separator.join(source)},
        })
        selection = {**article["selection"], "trackId": f"{language}-zh-CN"}
        lesson = browser.engine("open", selection)["lesson"]
        assert [line["text"] for line in lesson["sentences"]] == list(source)
        keys = "".join(unit["keys"][0] for line in lesson["sentences"] for unit in line["units"] if unit["keys"])
        for sequence, key in enumerate(keys):
            reply = browser.engine("input", {"selection": selection, "sequence": sequence, "key": key})
            assert not reply["rejected"], reply
        assert browser.engine("open", selection)["checkpoint"]["complete"]
        return selection, lesson

    def select_language(language):
        settings = browser.engine("getStudyPreferences", {"language": language})
        browser.engine("updateStudyPreferences", {
            "scope": language, "expectedVersion": settings["version"],
            "changes": {"referenceLanguages": ["zh-CN"]},
        })
        browser.run("""
            const target = arguments[0];
            const saved = JSON.parse(localStorage.getItem('study-preferences-v1') ?? '{}');
            saved.target = target;
            localStorage.setItem('study-preferences-v1', JSON.stringify(saved));
            setTimeout(() => location.reload(), 80);
        """, language)
        time.sleep(.35)

    def check_citation(citation, selector=".personal-card a"):
        assert citation["url"].startswith("https://") and citation["locator"]
        publisher = citation.get("source")
        if web:
            return browser.run("""
                const [selector, url, locator, publisher] = arguments;
                return [...document.querySelectorAll(selector)].some(link =>
                    link.getAttribute('href') === url && link.textContent.includes(locator) &&
                    (!publisher || link.textContent.includes(publisher)));
            """, selector, citation["url"], citation["locator"], publisher)
        label = f'{publisher} \u00b7 {citation["locator"]}' if publisher else citation["locator"]
        return label_point(browser, label, button=True)

    examples = [
        # Source: The Japan Foundation, Minna no Kyozai and Irodori Starter Lessons 10 and 1.
        ("ja", "Japanese requests and thanks",
         ("\u3053\u308c\u3092\u304f\u3060\u3055\u3044\u3002",
          "\u3061\u3087\u3063\u3068\u3001\u624b\u4f1d\u3063\u3066\u304f\u3060\u3055\u3044\u3002",
          "\u3042\u308a\u304c\u3068\u3046\u3054\u3056\u3044\u307e\u3059\u3002"),
         "typologue-japanese-expressions", "request-wo-kudasai", "request-te-kudasai",
         "requestContrast", "published-ja-request"),
        # Source: Korean Basic Dictionary entries 68797 and 89917.
        ("ko", "Korean ability and possibility",
         ("\uac08 \uc218 \uc788\ub2e4.", "\ubcfc \uc218 \uc5c6\ub2e4."),
         "typologue-korean-expressions", "ability-su-itda", "inability-su-eopda",
         "abilityContrast", "published-ko-ability"),
    ]
    back = '[data-personal="back"]'
    grammar_filter = '[data-personal="filter"][data-filter="grammar"]'
    grammar_group = '[data-personal="grammar-group"][data-grammar-group="{}"]'
    for language, title, source, catalog, entry, neighbor, kind, snapshot in examples:
        selection, lesson = import_studied(language, title, source)
        point = next(index for index, grammar in enumerate(lesson["sentences"][0]["grammar"])
                     if grammar.get("constructionId") == f"{catalog}:{entry}")
        target = {"kind": "grammar", "selection": selection, "sentence": 0, "point": point}
        choices = browser.engine("listArticleElements", {"selection": selection, "kind": "grammar"})["choices"]
        choice_index = next(index for index, row in enumerate(choices) if row["target"] == target)
        view = browser.engine("listRelatedExpressions", {"kind": "personal", "target": target})
        link_index, link = next((index, row) for index, row in enumerate(view["links"]) if row["kind"] == kind)
        linked = link["construction"]
        assert linked["evidence"]["catalogId"] == catalog and linked["evidence"]["entryId"] == neighbor, linked
        related = f'[data-personal="related"][data-index="{link_index}"]'

        if language == "ko":
            select_language(language)
        click('[data-action="nav-practice"]', CATALOG["nav.practice"], button=True)
        click(f'[data-lesson="{selection["lessonId"]}"]', title, button=True)
        click('[data-action="personal-elements"]', CATALOG["review.language_elements"])
        wait_for(lambda: found(CATALOG["review.source_articles"]), "initial article elements")
        click(grammar_filter, CATALOG["practice.grammar_tab"], button=True)

        if language == "ja":
            fixed = browser.engine("listArticleElements", {
                "selection": selection, "kind": "grammar", "expressionsOnly": True,
            })["choices"]
            phrase = source[2][:-1]
            assert [row["label"] for row in fixed] == [phrase], fixed
            click(grammar_group.format("fixed-expressions"), CATALOG["language_elements.fixed_expressions"], button=True)
            if web:
                wait_for(lambda: browser.run("""
                    const labels = [...document.querySelectorAll('[data-personal="choose"] strong')];
                    return labels.length === 1 && labels[0].textContent === arguments[0];
                """, phrase), "only the fixed thanks expression")
            else:
                wait_for(lambda: found(phrase) and not found(choices[choice_index]["label"]),
                         "only the fixed thanks expression")
            evidence = browser.engine("getPersonalItem", fixed[0]["target"])["snapshot"]["evidence"]
            wait_for(lambda: check_citation(evidence), "fixed expression citation")
            capture("published-fixed-expressions")
            click(grammar_group.format("all"), CATALOG["language_elements.all_grammar"], button=True)

        click(f'[data-personal="choose"][data-index="{choice_index}"]', choices[choice_index]["label"])
        relation_label = CATALOG[f"language_elements.relation.{kind}"]
        if web:
            wait_for(lambda: found(relation_label), "published relationship row")
        click(related, relation_label, scroll=True)
        wait_for(lambda: found(linked["form"]) and check_citation(link["evidence"], ".personal-relation a"),
                 "related published construction and clickable evidence")
        assert check_citation(linked["evidence"], ".personal-relation a")
        capture(snapshot)

        click('[data-personal="related-source"]', title, scroll=True)
        if web:
            wait_for(lambda: browser.run("""
                return document.querySelector('.personal-highlight p')?.textContent === arguments[0];
            """, source[1]), "exact related sentence highlight")
        else:
            wait_for(lambda: found(CATALOG["review.article_source_sentence"]) and found(source[1]),
                     "exact related sentence")
        capture(f"{snapshot}-source")
        click(back, CATALOG["common.back"])
        wait_for(lambda: check_citation(link["evidence"]), "return to the cited relationship")
        click(back, CATALOG["common.back"])
        if web:
            wait_for(lambda: browser.run("return document.activeElement?.matches(arguments[0]);", related),
                     "focus restored to the related expression")
        else:
            wait_for(lambda: found(CATALOG["review.language_elements"]), "return to Language Elements")
    print(f"{frontend}: published fixed expressions, Japanese requests and Korean ability, cited relationships and exact sources", flush=True)


def check_mistake_drill(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    selection = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}

    def visible(message):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", message)
        return label_point(browser, message)

    def click(selector, key, role=True):
        label = CATALOG[key]
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), label)
            browser.run("document.querySelector(arguments[0]).scrollIntoView({block: 'center'});", selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=role)

    open_drill = '[data-action="mistakes-open"]'
    scoped_drill = '[data-action="mistakes-open"][data-current="true"]'
    back = '[data-mistake="back"]'
    source_button = '[data-mistake="source"]'
    source_back = 'dialog[open] [data-mistake="source-back"]'
    back_label = CATALOG["common.back"]
    drill_label = CATALOG["mistakes.title"]
    answer = '#mistake-answer'
    check = '[data-mistake="check"]:enabled'
    layouts = [("wide", (1320, 880))]
    if not widescreen_only:
        layouts.append(("portrait", (390, 740)))

    def resize(layout, dimensions):
        browser.size(*dimensions)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", layout == "portrait"),
                 f"{layout} mistake drill")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*dimensions)
            wait_for(lambda: browser.run("return document.hasFocus();"), f"keyboard focus in {layout}")

    def activate(selector, label):
        tab_to(browser, web, selector, label, max_steps=40)
        top = focused_top(browser)
        browser.keys("\ue007")
        return top

    def drill_back_focused():
        if web:
            return has_keyboard_focus(browser, web, back, back_label)
        return browser.run("""
            let control = document.activeElement;
            while (control?.shadowRoot?.activeElement) control = control.shadowRoot.activeElement;
            return !!control?.closest('[flt-semantics-identifier="mistake-drill-back"]');
        """)

    def source_back_focused():
        return browser.run("""
            const web = arguments[0];
            let control = document.activeElement;
            while (control?.shadowRoot?.activeElement) control = control.shadowRoot.activeElement;
            const sourceBack = web ? control?.matches(arguments[1])
                : control?.closest('[flt-semantics-identifier="mistake-source-back"]');
            const title = document.querySelector(web ? 'dialog[open] #mistake-source-title'
                : '[flt-semantics-identifier="mistake-source-title"]');
            if (!sourceBack || !title) return false;
            const button = control.getBoundingClientRect();
            const heading = title.getBoundingClientRect();
            const context = web && document.querySelector('dialog[open] .mistake-context');
            return heading.height > 0 && heading.bottom <= button.top + 1 &&
                button.height > 0 && button.bottom <= innerHeight && button.top >= 0 &&
                (!context || context.getBoundingClientRect().bottom <= button.top + 1);
        """, web, source_back)

    def open_with_keyboard(selector, scroll=False):
        tab_to(browser, web, selector, drill_label, max_steps=40)
        if scroll:
            scroll_focused_action(browser, web, 36)
        top = focused_top(browser)
        browser.keys("\ue007")
        wait_for(drill_back_focused, "keyboard entry focuses Back in Mistake Words")
        return top

    def return_to_caller(selector, top, layout):
        if layout == "wide":
            tab_to(browser, web, back, back_label, max_steps=40)
            browser.keys("\ue007")
        else:
            browser.keys("\ue00c")
        wait_for(lambda: not drill_back_focused() and has_keyboard_focus(browser, web, selector, drill_label)
                 and abs(focused_top(browser) - top) <= 3,
                 "Mistake Words restores its originating action and scroll position")

    browser.run("""
        const bridge = window.__TAURI__;
        const gate = window.typologueMistakeGate = {bridge};
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            if (gate.operation && args?.request?.operation === gate.operation) {
                gate.operation = null;
                return new Promise(resolve => gate.release = resolve)
                    .then(() => bridge.core.invoke(command, args));
            }
            return bridge.core.invoke(command, args);
        }}};
    """)

    def hold(operation):
        browser.run("typologueMistakeGate.operation = arguments[0];", operation)

    def release():
        wait_for(lambda: browser.run("return !!typologueMistakeGate.release;"), "held Mistake Words request")
        browser.run("const release = typologueMistakeGate.release; delete typologueMistakeGate.release; release();")

    for layout, dimensions in layouts:
        resize(layout, dimensions)
        hold("generateMistakeDrill")
        opener_top = open_with_keyboard(open_drill, scroll=layout == "portrait")
        wait_for(lambda: visible(CATALOG["draft.loading"]), "empty drill loads with Back available")
        release()
        wait_for(lambda: visible(CATALOG["mistakes.empty"]) and drill_back_focused(),
                 "empty drill retains Back focus")
        return_to_caller(open_drill, opener_top, layout)
    resize(*layouts[0])
    wrong = browser.engine("input", {"selection": selection, "sequence": 0, "key": "x"})
    assert wrong["rejected"]
    restarted = browser.engine("restart", {"selection": selection, "sequence": wrong["checkpoint"]["sequence"]})
    before = restarted["checkpoint"]
    assert before["errors"] == 0
    archived = browser.engine("listPracticeAttempts", {"selection": selection})
    assert len(archived) == 1 and archived[0]["errors"] == 1
    opener_top = open_with_keyboard(open_drill)
    click(answer, "mistakes.answer", role=False)
    browser.keys("x")
    click(check, "mistakes.check")
    wait_for(lambda: visible(CATALOG["mistakes.try_again"]), "rejected mistake solution")
    click('[data-mistake="hint"]', "mistakes.show_input")
    original = browser.engine("open", selection)["lesson"]
    sentence = original["sentences"][0]
    expected = sentence["units"][0]["keys"][0]
    wait_for(lambda: visible(expected), "accepted input hint")
    progress_label = CATALOG["mistakes.progress"].format(count=1, total=1)
    activity = browser.engine("library")["recentPractice"]
    for layout, dimensions in layouts:
        resize(layout, dimensions)
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-mistakes-{layout}.png")
        hold("getMistakeSource")
        source_top = activate(source_button, original["title"])
        wait_for(lambda: visible(CATALOG["draft.loading"]) and source_back_focused(),
                 "the pending source has its visible Back control focused")
        release()
        if web:
            wait_for(lambda: browser.run("""
                return document.querySelector('dialog[open] .mistake-source-current')?.textContent === arguments[0]
                    && document.querySelectorAll('dialog[open] .mistake-context > p').length === 2;
            """, sentence["text"]), "exact original sentence and its neighbor")
        else:
            wait_for(lambda: visible(sentence["text"]) and visible(original["sentences"][1]["text"]),
                     "original source neighbors")
        wait_for(source_back_focused, "source resolution retains focus on the visible Back control")
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-mistake-source-{layout}.png")
        if layout == "wide":
            browser.keys("\ue00c")
        else:
            browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, source_button, original["title"])
                 and abs(focused_top(browser) - source_top) <= 3, "return to the exact source row")
        wait_for(lambda: visible(CATALOG["mistakes.try_again"]) and visible(expected) and visible(progress_label),
                 "feedback, hint and progress survive source dismissal")
        click(answer, "mistakes.answer", role=False)
        wait_for(lambda: browser.run("""
            let control = document.activeElement;
            while (control?.shadowRoot?.activeElement) control = control.shadowRoot.activeElement;
            return control?.value === 'x';
        """), "the original draft answer survives source dismissal")
    resize(*layouts[0])
    click(answer, "mistakes.answer", role=False)
    browser.chord("\ue009", "a")
    browser.keys(expected)
    click(check, "mistakes.check")
    wait_for(lambda: visible(CATALOG["mistakes.correct"]), "accepted original input")
    click('[data-mistake="next"]', "mistakes.next")
    result = CATALOG["mistakes.result"].format(count=1, total=1)
    wait_for(lambda: visible(result), "mistake drill result")
    assert browser.engine("open", selection)["checkpoint"] == before
    assert browser.engine("library")["recentPractice"] == activity
    return_to_caller(open_drill, opener_top, "wide")

    unrelated = {**selection, "lessonId": "irodori-greetings"}
    assert browser.engine("input", {"selection": unrelated, "sequence": 0, "key": "x"})["rejected"]
    assert len(browser.engine("generateMistakeDrill", {"trackId": selection["trackId"]})) == 2
    progress = before
    for key in "wagahaihanekodearunamaehamadanai":
        result = browser.engine("input", {"selection": selection, "sequence": progress["sequence"], "key": key})
        assert not result["rejected"], (key, result)
        progress = result["checkpoint"]
    assert progress["complete"]
    history = browser.engine("library")
    japanese_day = next(day for day in history["recentPractice"] if day["language"] == "ja")
    assert japanese_day["passages"] == japanese_day["completed"] == 1, japanese_day
    assert any(date["lessonId"] == selection["lessonId"] and date["revision"] == selection["revision"]
               and date["day"] == japanese_day["day"] for date in history["completionDates"])
    click('[data-action="nav-practice"]', "nav.practice", role=False)
    wait_for(lambda: visible(japanese_day["day"]), "completion date in My Practice")
    click('[data-lesson="soseki-cat-opening"]', "review.open")
    wait_for(lambda: visible(CATALOG["review.title"]), "completed passage review is open")
    for layout, dimensions in layouts:
        resize(layout, dimensions)
        review_top = open_with_keyboard(scoped_drill)
        wait_for(lambda: visible(progress_label) and drill_back_focused(),
                 "only the completed passage's word enters the drill")
        activate(source_button, original["title"])
        if web:
            wait_for(lambda: browser.run("""
                return document.querySelector('dialog[open] .mistake-source-current')?.textContent === arguments[0];
            """, sentence["text"]), "scoped drill source matches the archived sentence")
        else:
            wait_for(lambda: visible(original["sentences"][1]["text"]), "scoped drill original context")
        browser.keys("\ue00c")
        wait_for(lambda: visible(progress_label) and has_keyboard_focus(browser, web, source_button, original["title"]),
                 "scoped drill remains open after source dismissal")
        return_to_caller(scoped_drill, review_top, layout)
        wait_for(lambda: visible(CATALOG["review.title"]) and visible(sentence["text"]),
                 "return to the completed passage review and its passage tab")
        assert browser.engine("open", selection)["checkpoint"] == progress
    resize(*layouts[0])

    work = min((row for row in browser.engine("library")["works"]
                if row["id"] == "miyazawa-the-cat-office"), key=lambda row: row["revision"])
    portion_request = {"trackId": selection["trackId"], "workId": work["id"],
                       "revision": work["revision"], "start": 7, "end": 8}
    portion = browser.engine("beginWorkPortion", portion_request)
    preview = browser.engine("workPreview", {**portion_request, "windowStart": 6})
    preceding, observed, following = [row["text"] for row in preview["sentences"][:3]]
    portion_wrong = browser.engine("input", {"selection": portion, "sequence": 0, "key": "x"})
    assert portion_wrong["rejected"]
    click('[data-action="nav-practice"]', "nav.practice", role=False)
    wait_for(lambda: visible(CATALOG["practice.library_title"]) and visible(work["title"]),
             "My Practice lists the newly accepted historical portion")
    click(open_drill, "mistakes.title")

    words = browser.engine("generateMistakeDrill", {"trackId": selection["trackId"]})
    position, source_index = next((index, offset) for index, word in enumerate(words)
                                  for offset, row in enumerate(word["sources"]) if row["selection"] == portion)
    work_source = f'[data-mistake="source"][data-index="{source_index}"]'
    for index in range(position):
        wait_for(lambda: visible(CATALOG["mistakes.progress"].format(count=index + 1, total=len(words))),
                 "current item before advancing the language drill")
        click('[data-mistake="next"]', "mistakes.skip")

    for layout, dimensions in layouts:
        resize(layout, dimensions)
        tab_to(browser, web, work_source, work["title"])
        browser.keys("\ue007")
        if web:
            wait_for(lambda: browser.run("""
                const context = document.querySelector('dialog[open] .mistake-context');
                const lines = context ? [...context.querySelectorAll('p')] : [];
                const current = lines.findIndex(line => line.getAttribute('aria-current') === 'true');
                return current > 0 && lines[current - 1].textContent === arguments[0]
                    && lines[current].textContent === arguments[1] && lines[current + 1].textContent === arguments[2]
                    && lines[current].getBoundingClientRect().top >= context.getBoundingClientRect().top
                    && lines[current].getBoundingClientRect().bottom <= context.getBoundingClientRect().bottom;
            """, preceding, observed, following), "exact highlighted line with neighbors beyond the portion")
        else:
            wait_for(lambda: visible(preceding) and visible(observed) and visible(following),
                     "neighboring lines from the same historical work")
        wait_for(source_back_focused, "Back remains visible after scrolling to the portion source")
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-mistake-portion-source-{layout}.png")
        browser.keys("\ue00c")
        wait_for(lambda: has_keyboard_focus(browser, web, work_source, work["title"]),
                 "focus returns to the original portion source row")

    browser.run("""
        const bridge = window.__TAURI__;
        window.typologueMistakeSourceBridge = bridge;
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            if (args?.request?.operation === 'getMistakeSource') {
                args.request.payload.selection = {...args.request.payload.selection, revision: 9999};
            }
            return bridge.core.invoke(command, args);
        }}};
    """)
    try:
        browser.keys("\ue007")
        wait_for(lambda: visible(CATALOG["favorites.source_unavailable"]) and visible(observed) and source_back_focused(),
                 "unavailable source keeps its recorded excerpt inside the dialog")
        browser.keys("\ue00c")
        wait_for(lambda: has_keyboard_focus(browser, web, work_source, work["title"]),
                 "unavailable source returns to the same source row")
    finally:
        browser.run("""
            window.__TAURI__ = window.typologueMistakeSourceBridge;
            delete window.typologueMistakeSourceBridge;
        """)
    assert browser.engine("open", portion)["checkpoint"] == portion_wrong["checkpoint"]
    browser.run("window.__TAURI__ = typologueMistakeGate.bridge; delete window.typologueMistakeGate;")

    resize(*layouts[0])
    click(back, "common.back")
    wait_for(lambda: visible(CATALOG["practice.library_title"]), "return to My Practice to resume the portion")
    resume_label = CATALOG["portion.resume_range"].format(
        title=work["title"], range=portion_range_label(portion_request["start"], portion_request["end"]))
    activate(f'[data-action="resume-portion"][data-portion="{portion["lessonId"]}"]', resume_label)
    wait_for(lambda: visible(CATALOG["practice.focus.title"]), "resume the historical portion in Study")
    portion_study = browser.engine("open", portion)
    remaining = portion_study.get("inputKeys") or [
        [unit["keys"] for unit in row["units"]] for row in portion_study["lesson"]["sentences"]
    ]
    browser.keys("".join(keys[0] for keys in remaining[0][portion_study["checkpoint"]["unit"]:] if keys))
    finished = wait_for(lambda: state if (state := browser.engine("open", portion)["checkpoint"])["complete"] else None,
                        "complete the historical portion through Study")
    wait_for(lambda: visible(CATALOG["review.portion_complete"]), "Portion Completion opens")
    for layout, dimensions in layouts:
        resize(layout, dimensions)
        completion_top = open_with_keyboard(scoped_drill)
        wait_for(lambda: visible(progress_label) and drill_back_focused(),
                 "only the completed portion's word enters the drill")
        return_to_caller(scoped_drill, completion_top, layout)
        wait_for(lambda: visible(CATALOG["review.portion_complete"]), "return to the same Portion Completion view")
        assert browser.engine("open", portion)["checkpoint"] == finished
    print(f"{frontend}: mistake drill caller focus, pinned context beyond the portion, and preserved input", flush=True)


def check_recommended_pack(browser, frontend, snapshots, fixture, unrelated_archive, widescreen_only):
    web = frontend == "web"
    initial = browser.engine("getStorageOverview")
    recommendation, = initial["recommendedPacks"]
    pack_id = recommendation["packId"]
    revision = recommendation["revision"]
    title = CATALOG["resources.name.language_pack"].format(language=CATALOG["language.name.ko"])
    import_label = CATALOG["resources.import_named"].format(name=title)
    import_control = f'[data-action="resource-choose"][data-pack="{pack_id}"]'
    back_control = '[data-study-focus="resource-transfer-back"]'
    back = CATALOG["common.back"]
    picker = CATALOG["resource_import.choose_file"]

    def visible(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def open_catalog():
        if web:
            browser.click('[data-action="nav-resources"]')
        else:
            flutter_click(browser, CHINESE["resources"], button=True)

    def pick(path=None):
        tab_to(browser, web, import_control, import_label, exact=True, max_steps=50)
        browser.keys("\ue007")
        use_x11_file_picker(picker, path)
        focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))

    def assert_focus(selector, label, step):
        wait_for(lambda: has_keyboard_focus(browser, web, selector, label, exact=True), step)

    assert initial["totalBytes"] == sum(initial["categories"].values())
    assert not any(entry.get("release", {}).get("packId") == pack_id for entry in initial["entries"])
    assert fixture.stat().st_size == recommendation["archiveBytes"]
    with fixture.open("rb") as source:
        assert hashlib.file_digest(source, "sha256").hexdigest() == recommendation["archiveSha256"]
    open_catalog()
    published = CATALOG["resources.size.published"].format(size=f"{recommendation['archiveBytes'] / 1e6:.1f} MB")
    wait_for(lambda: visible(published), "recommended archive size")
    snapshots.mkdir(parents=True, exist_ok=True)
    browser.screenshot(snapshots / f"{frontend}-recommended-pack-wide.png")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait catalog")
        wait_for(lambda: visible(published), "portrait archive size")
        browser.screenshot(snapshots / f"{frontend}-recommended-pack-portrait.png")
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen catalog")
        focus_x11_window(1320, 880)

    pick()
    assert_focus(import_control, import_label, "canceled picker returns to recommended pack")
    pick(unrelated_archive)
    wait_for(lambda: visible(CATALOG["resource_import.failed"]), "reject archive for a different pack")
    assert_focus(back_control, back, "failed preview Back")
    retry_control = '[data-action="resource-pick-again"]'
    tab_to(browser, web, retry_control, picker, exact=True)
    browser.keys("\ue007")
    use_x11_file_picker(picker, None)
    focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))
    assert_focus(import_control, import_label, "canceling a retry returns to the recommended pack")

    pick(unrelated_archive)
    wait_for(lambda: visible(CATALOG["resource_import.failed"]), "reject the unrelated archive again")
    tab_to(browser, web, retry_control, picker, exact=True)
    browser.keys("\ue007")
    use_x11_file_picker(picker, fixture)
    focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))
    wait_for(lambda: visible(CATALOG["resource_import.estimated_installed"]), "verified Korean archive preview")
    assert not visible(CATALOG["resource_import.failed"]), "preview still shows the previous picker failure"
    assert_focus(back_control, back, "Korean archive preview Back")
    tab_to(browser, web, '[data-action="resource-install"]', CATALOG["common.import"], exact=True)
    browser.keys("\ue007")
    wait_for(lambda: visible(CATALOG["resource_import.complete"]), "Korean starter installation")
    after = browser.engine("getStorageOverview")
    assert not after["recommendedPacks"]
    entry, = (entry for entry in after["entries"] if entry.get("release", {}).get("packId") == pack_id)
    assert entry["packLanguage"] == "ko" and entry["release"]["revision"] == revision
    assert set(entry["release"]["contents"]) == {"dictionary", "curriculum"}
    assert 0 < entry["sizeBytes"] < recommendation["archiveBytes"]
    assert after["categories"]["languagePack"] == initial["categories"]["languagePack"] + entry["sizeBytes"]
    tab_to(browser, web, '.resource-transfer-actions [data-action="resource-cancel"]', CATALOG["common.done"], exact=True)
    browser.keys("\ue007")
    installed_name = CATALOG["resources.release_name"].format(name=title, revision=revision)
    installed_control = f'[data-action="storage-detail"][data-entry="{entry["id"]}"]'
    installed_label = CATALOG["storage.manage_named"].format(name=installed_name)
    assert_focus(installed_control, installed_label, "installed Korean pack gets focus")
    wait_for(lambda: not visible(published), "published size replaced by installed size")
    bundled = next(item for item in after["entries"] if item["id"] == "bundled")
    browser.engine("selectResourceRelease", {"releaseId": bundled["id"], "fingerprint": bundled["release"]["fingerprint"]})
    open_catalog()
    tab_to(browser, web, installed_control, installed_label, exact=True, max_steps=50)
    browser.keys("\ue007")
    wait_for(lambda: visible(CATALOG["resources.contents"]) and visible(CATALOG["resources.contents.dictionary"]),
             "installed Korean pack contents")
    remove_control = '[data-action="resource-remove"]'
    remove_label = CATALOG["resources.uninstall"]
    cancel_control = '[data-action="resource-remove-cancel"]'
    cancel_label = CATALOG["common.cancel"]
    tab_to(browser, web, remove_control, remove_label, exact=True)
    browser.keys("\ue007")
    assert_focus(cancel_control, cancel_label, "uninstall dialog focuses Cancel")
    wait_for(lambda: visible(CATALOG["resources.study_records"]) and visible(CATALOG["common.retained"]),
             "uninstall preserves study records")
    browser.keys("\ue007")
    assert_focus(remove_control, remove_label, "cancel restores the exact Uninstall action")
    browser.keys("\ue007")
    assert_focus(cancel_control, cancel_label, "reopened uninstall dialog")
    tab_to(browser, web, '[data-action="resource-remove-confirm"]', remove_label, exact=True)
    browser.keys("\ue007")
    wait_for(lambda: visible(published), "recommendation restored after uninstall")
    assert_focus(import_control, import_label, "uninstall focuses the restored recommendation")
    assert browser.engine("getStorageOverview")["recommendedPacks"] == [recommendation]
    print(f"{frontend}: recommended archive size, scoped picker, installed bytes and return focus", flush=True)


def check_storage_refresh_recovery(browser, frontend):
    web = frontend == "web"
    browser.run("""
        const bridge = window.__TAURI__;
        const state = window.inventoryRecovery = {reads: 0, failures: 0, retry: false};
        window.restoreInventoryBridge = () => { window.__TAURI__ = bridge; };
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            if (args?.request?.operation !== 'getStorageOverview') return bridge.core.invoke(command, args);
            if (++state.reads > 1 && !state.retry) {
                state.failures++;
                throw {code: 'connection_lost'};
            }
            const inventory = await bridge.core.invoke(command, args);
            return {...inventory, compactionPending: !state.retry};
        }}};
    """)

    def visible(label):
        if web:
            return browser.run('return document.body.innerText.includes(arguments[0]);', label)
        return label_point(browser, label)

    try:
        if web:
            browser.click('[data-action="nav-resources"]')
        else:
            flutter_click(browser, CATALOG["nav.resources"], button=True)
        inventory = CATALOG["resources.language_packs"]
        error = CATALOG["storage.load_failed"]
        wait_for(lambda: visible(inventory), "storage inventory loaded")
        assert not visible(error)
        target = '[data-action="storage-overview"]'
        target_label = CATALOG["storage.open_details"]
        tab_to(browser, web, target, target_label, max_steps=35)
        wait_for(lambda: visible(error), "failed background refresh has a visible error")
        assert visible(inventory), "the previous inventory stays visible"
        assert browser.run('return window.inventoryRecovery.failures > 0;')
        assert has_keyboard_focus(browser, web, target, target_label)
        tab_to(browser, web, '[data-action="storage-retry"]', CATALOG["common.retry"],
               reverse=web, exact=True, max_steps=60)
        browser.run('window.inventoryRecovery.retry = true;')
        browser.keys("\ue007")
        wait_for(lambda: not visible(error) and visible(inventory), "retry restores the storage inventory")
        assert browser.run('return window.inventoryRecovery.reads >= 3;')
    finally:
        browser.run('window.restoreInventoryBridge();')
    print(f"{frontend} storage inventory: background failure preserves rows and keyboard focus, and the retry succeeds",
          flush=True)


def install_with_progress_recovery(browser, web):
    tab_to(browser, web, '[data-action="resource-install"]', CATALOG["common.import"], exact=True, max_steps=50)
    browser.run("""
        const bridge = window.__TAURI__;
        let release;
        const resultGate = new Promise(resolve => { release = resolve; });
        window.resourceProgressReads = 0;
        window.finishResourceProgressCheck = () => {
            window.__TAURI__ = bridge;
            release();
        };
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const operation = args?.request?.operation;
            if (operation === 'commitResourceImport') {
                const result = await bridge.core.invoke(command, args);
                await resultGate;
                return result;
            }
            if (operation === 'getResourceImportProgress') {
                const reads = ++window.resourceProgressReads;
                if (reads === 1) return {stage: 'staging', bytesRead: 40, totalBytes: 100, canCancel: true};
                if (reads === 2) throw {code: 'connection_lost'};
                return {stage: 'publishing', bytesRead: 100, totalBytes: 100, canCancel: false};
            }
            return bridge.core.invoke(command, args);
        }}};
    """)
    cancel = CATALOG["resource_import.cancel"]
    back = CATALOG["common.back"]
    publishing = CATALOG["resource_import.publishing"]
    try:
        browser.keys("\ue007")
        if web:
            wait_for(lambda: browser.run("""
                const progress = document.querySelector('[data-resource-progress]');
                return progress?.hasAttribute('value') && progress.value === 40;
            """), "measured archive staging progress")
            wait_for(lambda: browser.run("""
                const label = document.querySelector('[data-resource-progress-status]');
                return label?.textContent.trim() === arguments[0]
                    && !document.querySelector('[data-resource-progress]').hasAttribute('value')
                    && [...document.querySelectorAll('[data-action="resource-cancel-build"]')]
                        .every(button => button.disabled);
            """, publishing), "publication locks cancellation after a lost progress reply")
        else:
            wait_for(lambda: browser.run("""
                return [...document.querySelectorAll('flt-semantics')].some(node =>
                    ['aria-valuetext', 'aria-label'].some(attribute => node.getAttribute(attribute)?.includes('40%')));
            """), "measured Flutter archive staging progress")
            wait_for(lambda: label_point(browser, publishing), "Flutter resumes progress updates after a lost reply")
            assert browser.run("""
                const labels = [...arguments];
                return [...document.querySelectorAll('flt-semantics[flt-tappable]')].every(node =>
                    !labels.includes((node.getAttribute('aria-label') || node.textContent).trim()));
            """, cancel, back), "Flutter publication disables Cancel and Back"
        assert browser.run('return window.resourceProgressReads >= 3;')
    finally:
        browser.run('window.finishResourceProgressCheck();')


def check_resource_releases(browser, binary, frontend, snapshot_dir, archive, install, widescreen_only):
    is_web = frontend == "web"
    managed = f"installed:{install.name}"
    scope = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    before = browser.engine("input", {"selection": scope, "sequence": 0, "key": "w"})["checkpoint"]

    def item(entry_id):
        return next((entry["release"] for entry in browser.engine("getStorageOverview")["entries"]
                     if entry["id"] == entry_id), None)

    def click(selector, label):
        if is_web:
            wait_for(lambda: browser.run("const e=document.querySelector(arguments[0]); return !!e && !e.disabled;", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def visible(label):
        if is_web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def open_release(entry_id):
        click('[data-action="nav-resources"]', CHINESE["resources"])
        release = item(entry_id)
        title = CATALOG["resources.release_name"].format(name=release["packId"], revision=release["revision"])
        click(f'[data-entry="{entry_id}"]', CATALOG["storage.manage_named"].format(name=title))

    def new_window():
        browser.close()
        browser.launch(binary)
        wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "restarted app bridge")
        browser.size(1320, 880)

    def capture(view):
        time.sleep(.25)
        browser.screenshot(snapshot_dir / f"{frontend}-resource-{view}-wide.png")
        if not widescreen_only:
            browser.size(390, 740)
            wait_for(lambda: browser.run("return innerWidth < 768"), "portrait resource screen")
            time.sleep(.25)
            browser.screenshot(snapshot_dir / f"{frontend}-resource-{view}-portrait.png")
            browser.size(1320, 880)
            wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen resource screen")
            time.sleep(.25)

    assert browser.engine("library")["canImportResources"]
    click('[data-action="nav-resources"]', CHINESE["resources"])
    picker_title = CATALOG["resource_import.choose_file"]
    import_label = CATALOG["resource_import.title"]
    choose_selector = '[data-action="resource-choose"][data-study-focus="resource-choose"]'
    back_selector = '[data-study-focus="resource-transfer-back"]'
    back_label = CATALOG["common.back"]

    def choose(label, path=None):
        wait_for(lambda: visible(label), f"visible import action {label}")
        tab_to(browser, is_web, choose_selector, label, exact=True, max_steps=50)
        browser.keys("\ue007")
        use_x11_file_picker(picker_title, path)
        focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))

    choose(import_label)
    wait_for(lambda: has_keyboard_focus(browser, is_web, choose_selector, import_label, exact=True),
             "file picker cancellation returns to Import resource")
    assert not install.exists() and archive.is_file()

    choose(import_label, archive)
    estimated = CATALOG["resource_import.estimated_installed"]
    wait_for(lambda: visible(estimated), "resource import preview")
    wait_for(lambda: has_keyboard_focus(browser, is_web, back_selector, back_label, exact=True), "resource preview Back")
    capture("import-preview")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, choose_selector, import_label, exact=True),
             "preview Back returns to Import resource")
    assert not install.exists() and archive.is_file()

    open_release("bundled")
    update_label = CATALOG["resource_import.update"]
    choose(update_label, archive)
    wait_for(lambda: has_keyboard_focus(browser, is_web, back_selector, back_label, exact=True), "update preview Back")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, choose_selector, update_label, exact=True),
             "update preview Back returns to the same release")
    click('[data-action="nav-resources"]', CHINESE["resources"])
    choose(import_label, archive)
    wait_for(lambda: visible(estimated), "confirmed source preview")
    install_with_progress_recovery(browser, is_web)
    wait_for(lambda: visible(CATALOG["resource_import.complete"]), "completed archive import")
    wait_for(lambda: visible(CATALOG["resource_import.original_retained"]), "retained original in result")
    assert install.is_dir() and archive.is_file()
    assert item(managed)["selected"] and not item(managed)["running"]
    capture("import-result")
    tab_to(browser, is_web, '.resource-transfer-actions [data-action="resource-cancel"]',
           CATALOG["common.done"], exact=True, max_steps=50)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, is_web, choose_selector, import_label, exact=True),
             "successful import returns to Import resource")
    open_release("bundled")
    click('[data-action="resource-select"]', CATALOG["resources.release_use_bundled"])
    wait_for(lambda: item("bundled")["selected"], "cancelled restart selection")
    wait_for(lambda: not visible(CATALOG["resources.release_use_bundled"]), "updated bundled release controls")
    wait_for(lambda: visible(CATALOG["resources.release_running"]) and visible(CATALOG["resources.release_selected"]),
             "current and next launch are shown together")
    assert {"dictionary", "curriculum"}.issubset(item("bundled")["contents"])
    wait_for(lambda: visible(CATALOG["resources.contents"]) and visible(CATALOG["resources.contents.dictionary"]),
             "verified language pack contents are displayed")
    capture("language-pack")

    open_release(managed)
    click('[data-action="resource-select"]', CATALOG["resources.release_use"])
    wait_for(lambda: item(managed)["selected"], "managed selection before restart")
    assert item("bundled")["running"]
    capture("next-release")
    new_window()
    assert item(managed)["running"] and not item(managed)["canRemove"]
    open_release("bundled")
    click('[data-action="resource-select"]', CATALOG["resources.release_use_bundled"])
    wait_for(lambda: item("bundled")["selected"], "built-in selection before restart")
    new_window()
    assert item("bundled")["running"] and item(managed)["canRemove"]
    assert browser.engine("open", scope)["checkpoint"] == before

    open_release(managed)
    click('[data-action="resource-remove"]', CATALOG["resources.uninstall"])
    wait_for(lambda: visible(CATALOG["resources.study_records"]), "study data retention in the removal dialog")
    capture("uninstall")
    click('[data-action="resource-remove-cancel"]', CATALOG["common.cancel"])
    if not is_web:
        wait_for(lambda: not browser.run("return !!document.querySelector('flt-semantics[role=alertdialog]');"), "uninstall confirmation closed")
        time.sleep(.2)
    assert install.is_dir()
    click('[data-action="resource-remove"]', CATALOG["resources.uninstall"])
    if is_web:
        click('[data-action="resource-remove-confirm"]', CATALOG["resources.uninstall"])
    else:
        def confirm_button():
            return browser.run("""
                const dialog = document.querySelector('flt-semantics[role=alertdialog]');
                const button = [...dialog?.querySelectorAll('[role=button]') ?? []]
                    .find(item => item.textContent.trim() === arguments[0]);
                if (!button) return null;
                const box = button.getBoundingClientRect();
                return box.width > 0 && box.height > 0 ? [Math.round(box.x + box.width / 2), Math.round(box.y + box.height / 2)] : null;
            """, CATALOG["resources.uninstall"])
        wait_for(confirm_button, "uninstall confirmation button")
        time.sleep(.25)
        browser.pointer(*wait_for(confirm_button, "settled uninstall confirmation button"))
    wait_for(lambda: item(managed) is None and not install.exists(), "inactive release uninstalled")
    assert browser.engine("open", scope)["checkpoint"] == before
    print(f"{frontend} resource releases: native picker, preview, install, relaunch, fallback, removal and preserved checkpoint", flush=True)


def check_resource_details(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    inventory = browser.engine("getStorageOverview")
    entries = {item["id"]: item for item in inventory["entries"]}
    model = entries["local-inference"]
    translation = entries["local-translation"]
    voice = entries["bundled-voice"]
    assert model["sizeBytes"] > 0 and model["details"]["runtime"] == "llama.cpp"
    assert translation["details"]["sharedBytes"] == model["sizeBytes"]
    assert translation["sizeBytes"] == inventory["categories"]["translationModel"] == 0
    assert "zh-CN" in translation["details"]["directions"]["ja"]
    assert any(row["tag"] == "ja" and row["canPreview"] for row in voice["details"]["languages"])

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button)

    def visible(label):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", label)
        return label_point(browser, label)

    def open_entry(entry, *, from_storage=False):
        selector = f'[data-action="storage-detail"][data-entry="{entry["id"]}"]'
        name = CATALOG[entry["labelKey"]]
        label = CATALOG["storage.view_named" if from_storage else "storage.manage_named"].format(name=name)
        click(selector, label)

    def capture(view):
        for shape, dimensions in [("wide", (1320, 880)), *([] if widescreen_only else [("portrait", (390, 740))])]:
            browser.size(*dimensions)
            wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", shape == "portrait"),
                     "resource details viewport")
            time.sleep(.24)
            browser.screenshot(snapshots / f"{frontend}-resource-{view}-{shape}.png")
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768;"), "resource details wide viewport")

    def back():
        click('[data-action="storage-back"]', CATALOG["common.back"])

    click('[data-action="nav-resources"]', CHINESE["resources"], button=False)
    open_entry(model)
    wait_for(lambda: visible("llama.cpp") and visible(CATALOG["resources.model_weights"]), "local model details")
    capture("language-model")
    back()
    open_entry(translation)
    wait_for(lambda: visible(CATALOG["resources.translation_directions"]), "shared translation directions")
    capture("translation-model")
    click('[data-entry="local-inference"]', CATALOG["resources.shared_model"])
    wait_for(lambda: visible("llama.cpp"), "translation links to its actual model")
    back()
    back()

    click('[data-action="storage-overview"]', CATALOG["storage.title"])
    wait_for(lambda: visible(CATALOG["storage.used_by_app"]), "storage overview before opening recordings")
    open_entry(voice, from_storage=True)
    wait_for(lambda: visible(CATALOG["resources.recorded_voice"]), "recording metadata")
    capture("voice-pack")
    browser.run("""
        const play = HTMLMediaElement.prototype.play;
        HTMLMediaElement.prototype.play = function () {
            if (this.src.startsWith('data:audio/wav;base64,UklGR')) {
                window.typologuePreviewSource = this.src;
                return Promise.resolve();
            }
            return play.call(this);
        };
    """)
    clip = browser.engine("previewResourceRecording", {
        "releaseId": voice["details"]["releaseEntry"],
        "fingerprint": voice["details"]["fingerprint"],
        "language": "ja",
    })
    click('[data-action="storage-voice-preview"][data-language="ja"]',
          CATALOG["a11y.preview_voice"].format(language=CHINESE["japanese"]))
    wait_for(lambda: browser.run("return window.typologuePreviewSource === arguments[0];", clip),
             "verified pack audio plays")
    click('[data-entry="bundled"]', CATALOG["resources.manage_owner_pack"])
    wait_for(lambda: visible(CATALOG["resources.release_bundled"]), "owning release")
    back()
    back()
    wait_for(lambda: visible(CATALOG["storage.used_by_app"]), "return to storage")
    print(f"{frontend}: installed runtime, shared translation, verified language-pack playback and return routes", flush=True)


def check_article_import_navigation(browser, frontend, snapshots, widescreen_only, profile):
    web = frontend == "web"
    open_import = '[data-action="open-import"]'
    import_back = '.page-header [data-action="cancel-import"]'
    cancel = '#article-import [data-action="cancel-import"]'
    choose_file = '[data-action="choose-import-file"]'
    submit = '#article-import button[type="submit"]'
    search = '#discover-query'
    filter_control = '[data-action="discover-filter"]'
    text_mode = '[data-action="import-text"]'
    file_mode = '[data-action="import-file"]'
    title = "I Am a Cat"
    original = "\u543e\u8f29\u306f\u732b\u3067\u3042\u308b\u3002"
    url = "https://example.invalid/typologue/article"
    feed_title = "\u5bcc\u58eb\u5c71\u304c\u96ea\u3067\u767d\u304f\u306a\u3063\u305f"
    feed_id = "article-import-navigation-fixture"
    good_file = profile / "I Am a Cat.txt"
    bad_file = profile / "unsupported.bin"
    good_file.write_text(original, encoding="utf-8")
    bad_file.write_bytes(b"unsupported file fixture")

    def visible(selector, value):
        if not web:
            return label_point(browser, value)
        return browser.run("""
            return [...document.querySelectorAll(arguments[0])].some(node =>
                node.getClientRects().length && node.textContent.includes(arguments[1]));
        """, selector, value)

    def click(selector, key, *, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;",
                                         selector), key)
            browser.click(selector)
        else:
            flutter_click(browser, CATALOG[key], button=button)

    def activate(selector, key, *, reverse=False):
        tab_to(browser, web, selector, CATALOG[key], exact=True, reverse=reverse, max_steps=40)
        browser.keys("\ue007")

    def focus(selector, key):
        wait_for(lambda: has_keyboard_focus(browser, web, selector, CATALOG[key], exact=True),
                 f"keyboard focus on {key}")

    def active_text():
        return browser.run("""
            let field = document.activeElement;
            while (field?.shadowRoot?.activeElement) field = field.shadowRoot.activeElement;
            return field?.value ?? field?.getAttribute('aria-valuetext') ?? null;
        """)

    def verify_value(selector, key, value):
        if not web and selector == "#import-url":
            for _ in range(20):
                if active_text() == value:
                    break
                browser.keys("\ue004")
                time.sleep(.12)
        else:
            click(selector, key, button=False)
        wait_for(lambda: active_text() == value, f"draft retained in {key}")

    def paste(value):
        wait_for(lambda: browser.run("""
            return document.activeElement instanceof HTMLInputElement ||
                document.activeElement instanceof HTMLTextAreaElement;
        """), "editable field for pasted text")
        browser.run("""
            const field = document.activeElement;
            field.value = arguments[0];
            field.dispatchEvent(new InputEvent('input', {
                data: arguments[0], inputType: 'insertFromPaste', bubbles: true,
            }));
        """, value)

    def enter_value(selector, key, value):
        click(selector, key, button=False)
        wait_for(lambda: browser.run("""
            const field = document.activeElement;
            return arguments[0] ? field?.matches(arguments[1])
                : (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) &&
                  field.getAttribute('aria-label') === arguments[2];
        """, web, selector, CATALOG[key]), f"editable {key}")
        if not web:
            time.sleep(.2)
        paste(value)
        wait_for(lambda: active_text() == value, f"entered {key}")

    def capture(mode, layout):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-article-import-{mode}-{layout}.png")

    def pick_file(path=None):
        browser.run("window.articleImportPickerCanceled = arguments[0];", path is None)
        activate(choose_file, "import.article.choose_article_file")
        upload = wait_for(lambda: browser.element('[data-article-import-upload]'), "host article file input")
        assert browser.run("return document.querySelectorAll('input[type=file]').length === 1;")
        if path is not None:
            browser.remote("POST", f"/element/{upload}/value", {"text": str(path)})
        focus(choose_file, "import.article.choose_article_file")

    browser.run("""
        const [testUrl, feedId, feedTitle] = arguments;
        const fileClick = HTMLInputElement.prototype.click;
        HTMLInputElement.prototype.click = function () {
            if (this.type !== 'file') return fileClick.call(this);
            if (!this.isConnected || !this.hidden) throw new Error('Article input must be attached and hidden');
            document.querySelector('[data-article-import-upload]')?.removeAttribute('data-article-import-upload');
            this.setAttribute('data-article-import-upload', '');
            if (window.articleImportPickerCanceled) {
                document.activeElement?.blur();
                this.dispatchEvent(new Event('cancel', {bubbles: true}));
            }
        };
        const bridge = window.__TAURI__;
        window.articleImportFailedRequests = 0;
        window.articleImportFeedRequests = 0;
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            const request = args?.request;
            if (request?.operation === 'importArticle' && request.payload.source?.url === testUrl) {
                window.articleImportFailedRequests++;
                throw {code: window.articleImportDenyURL ? 'public_access_denied' : 'network_failure'};
            }
            if (request?.operation === 'importArticle' && request.payload.source?.itemId === feedId) {
                window.articleImportFeedRequests++;
                throw {code: 'article_access_required'};
            }
            if (request?.operation === 'listFeedArticles' && request.payload.language === 'ja' && window.articleImportFeedVisible) {
                return [{sourceId: 'nhk_news_main', itemId: feedId, language: 'ja', title: feedTitle,
                    url: 'https://example.invalid/typologue/feed', publishedAt: null}];
            }
            return bridge.core.invoke(command, args);
        }}};
    """, url, feed_id, feed_title)
    click('[data-action="nav-discover"]', "nav.discover")
    click(filter_control, "discover.all_sources", button=False)
    click('.discover-filter-dialog button[value="source:pack:aozora"]', "discover.source.aozora")
    source = CATALOG["discover.source.aozora"]
    sessions = browser.engine("listPracticeSessions", {})

    sizes = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 820, "portrait")]
    for width, height, layout in sizes:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "article import viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        click(search, "discover.search_or_url", button=False)
        paste(CHINESE["cat"])
        tab_to(browser, web, open_import, CATALOG["import.article.import_text"], exact=True)
        opener_top = focused_top(browser)
        browser.keys("\ue007")
        focus(import_back, "common.back")
        enter_value('#import-title', "import.article.article_title", title)
        enter_value('#import-text', "import.article.original", original)
        if web:
            choose_web_language(browser, "#import-language", "en")
        else:
            click("", "language.learning_language")
            click("", "language.name.en")
        click(file_mode, "import.article.local_file", button=False)
        pick_file(good_file)
        wait_for(lambda: visible('#import-filename', good_file.name), "valid file selected")
        pick_file()
        assert visible('#import-filename', good_file.name)
        pick_file(bad_file)
        wait_for(lambda: visible('#import-error', CATALOG["import.article.invalid_file"]), "unsupported file error")
        assert visible('#import-filename', good_file.name)
        focus(choose_file, "import.article.choose_article_file")
        capture("file", layout)
        pick_file(good_file)
        wait_for(lambda: not visible('#import-error', CATALOG["import.article.invalid_file"]),
                 "reselecting the retained article clears the replacement error")
        click(text_mode, "import.article.paste_text", button=False)
        verify_value('#import-title', "import.article.article_title", title)
        verify_value('#import-text', "import.article.original", original)
        assert visible('#import-language', CHINESE["english"])
        capture("text", layout)
        activate(import_back, "common.back", reverse=True)
        focus(open_import, "import.article.import_text")
        assert browser.run("return !document.querySelector('[data-article-import-upload]');")
        wait_for(lambda: abs(focused_top(browser) - opener_top) <= 3, "original import opener position")
        assert visible(filter_control, source)
        verify_value(search, "discover.search_or_url", CHINESE["cat"])
        paste(url)
        browser.keys("\ue007")
        focus(import_back, "common.back")
        verify_value('#import-url', "import.article.url", url)
        failures = browser.run("return window.articleImportFailedRequests;")
        browser.run("window.articleImportDenyURL = false;")
        click(submit, "import.article.fetch")
        wait_for(lambda: visible('#import-error', CATALOG["import.article.url_error"]), "failed URL extraction in the form")
        assert not visible('#import-publisher', CATALOG["import.article.open_publisher"])
        focus(submit, "import.article.fetch")
        browser.run("window.articleImportDenyURL = true;")
        browser.keys("\ue007")
        wait_for(lambda: browser.run("return window.articleImportFailedRequests;") == failures + 2,
                 "retry the unchanged URL from the failed submit control")
        wait_for(lambda: visible('#import-error', CATALOG["import.article.access_denied"]) and
                 visible('#import-publisher', CATALOG["import.article.open_publisher"]),
                 "access denial and publisher link in the form")
        if web:
            assert browser.run("return document.querySelector('#import-publisher').href === arguments[0];", url)
        focus(submit, "import.article.fetch")
        capture("url", layout)
        verify_value('#import-url', "import.article.url", url)
        if layout == "portrait":
            browser.keys("\ue00c")
        else:
            activate(cancel, "common.cancel")
        wait_for(lambda: active_text() == url and visible(filter_control, source),
                 "Discover restores the original URL field and active filter")
        paste("")

    assert browser.run("return window.articleImportFailedRequests;") == len(sizes) * 2
    activate(open_import, "import.article.import_text")
    focus(import_back, "common.back")
    enter_value('#import-text', "import.article.original", original)
    activate(submit, "import.article.title")
    wait_for(lambda: visible("main h1, .overview h1", CATALOG["article.overview"]), "imported article overview")
    activate('[data-action="overview-back"]', "common.back", reverse=True)
    focus(open_import, "import.article.import_text")
    assert visible(filter_control, source)
    library = browser.engine("library")
    article, = [item for item in library["lessons"] if item["source"] == "local-text"]
    assert browser.engine("loadArticle", {"articleId": article["id"]})["body"] == original
    assert browser.engine("listPracticeSessions", {}) == sessions

    browser.run("window.articleImportFeedVisible = true;")
    browser.size(1320, 880)
    wait_for(lambda: browser.run("return innerWidth >= 768;"), "widescreen Discover preview")
    click('[data-action="nav-discover"]', "nav.discover")
    click(filter_control, "discover.source.aozora", button=False)
    click('.discover-filter-dialog button[value="source:"]', "discover.all_sources")
    preview = f'[data-preview-kind="feed"][data-preview-id="{feed_id}"]'
    if web:
        wait_for(lambda: visible("h2", feed_title), "cached feed headline")
        browser.click(preview)
    else:
        flutter_click(browser, feed_title)
    open_feed = f'#discover-preview-pane [data-action="open-feed-article"][data-feed-item="{feed_id}"]'
    click(open_feed, "discover.open_article")
    wait_for(lambda: visible('#import-error', CATALOG["import.article.access_required"]) and
             visible('#import-publisher', CATALOG["import.article.open_publisher"]), "publisher terms on feed extraction")
    focus(submit, "import.article.fetch")
    browser.keys("\ue007")
    wait_for(lambda: browser.run("return window.articleImportFeedRequests === 2;"),
             "Enter retries the original feed item after opening it with the pointer")
    focus(submit, "import.article.fetch")
    browser.keys("\ue00c")
    focus(open_feed, "discover.open_article")
    print(f"{frontend}: article import navigation, drafts, chooser cancellation, URL retry and publisher access", flush=True)


def check_epub_import(browser, frontend, snapshots, widescreen_only, profile):
    web = frontend == "web"

    def click(selector, key, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, CATALOG[key], button=button)

    def visible(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def capture(name):
        time.sleep(.32)
        browser.screenshot(snapshots / f"{frontend}-{name}.png")

    book_file = profile / "Read at Home.epub"
    long_member = "/".join(["\u7ae0" * 60] * 3 + ["distant.xhtml"])
    with zipfile.ZipFile(book_file, "w", zipfile.ZIP_DEFLATED) as book:
        book.writestr("mimetype", "application/epub+zip", zipfile.ZIP_STORED)
        book.writestr("META-INF/container.xml", """
            <container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
              <rootfiles><rootfile full-path="EPUB/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
            </container>
        """)
        book.writestr("EPUB/content.opf", """
            <package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
              <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                <dc:identifier id="id">typologue-fixture</dc:identifier><dc:title>Read at Home</dc:title><dc:language>en</dc:language>
                <dc:creator>Typologue fixture</dc:creator>
                <meta property="dcterms:modified">2026-12-07T00:00:00Z</meta>
              </metadata>
              <manifest>
                <item id="navigation" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                <item id="first" href="chapters/first.xhtml" media-type="application/xhtml+xml"/>
                <item id="long-path" href="LONG_MEMBER" media-type="application/xhtml+xml"/>
                <item id="second" href="chapters/second%20chapter.xhtml" media-type="application/xhtml+xml"/>
              </manifest>
              <spine><itemref idref="first"/><itemref idref="long-path"/><itemref idref="second"/></spine>
            </package>
        """.replace("LONG_MEMBER", long_member))
        book.writestr(f"EPUB/{long_member}", "<html><body><p>Unsupported chapter path.</p></body></html>")
        book.writestr("EPUB/nav.xhtml", """
            <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
              <head><title>Contents</title></head><body><nav epub:type="toc"><ol>
                <li><a href="chapters/second%20chapter.xhtml"><img src="evening.png" alt="Evening reading"/></a></li>
                <li><a href="chapters/first.xhtml"><img src="earlier.png" title="Earlier page"/></a></li>
              </ol></nav></body>
            </html>
        """)
        book.writestr("EPUB/chapters/first.xhtml", """
            <html xmlns="http://www.w3.org/1999/xhtml"><head><title>Earlier page</title></head>
              <body><p>Another chapter.</p></body></html>
        """)
        book.writestr("EPUB/chapters/second chapter.xhtml", """
            <html xmlns="http://www.w3.org/1999/xhtml">
              <head><title>Read at Home</title></head>
              <body><main><p>Read at home.</p><script>Ignore this content.</script></main></body>
            </html>
        """)
    corrupt_file = profile / "unreadable.epub"
    corrupt_file.write_text("invalid EPUB data", encoding="ascii")
    browser.run("""
        const click = HTMLInputElement.prototype.click;
        HTMLInputElement.prototype.click = function () {
          if (this.type !== 'file') return click.call(this);
          if (!this.isConnected || !this.hidden) throw new Error('EPUB input must be attached and hidden');
          document.querySelector('[data-smoke-upload]')?.removeAttribute('data-smoke-upload');
          this.setAttribute('data-smoke-upload', '');
        };
    """)

    def upload(path):
        click('[data-action="choose-import-file"]', "import.article.choose_article_file", button=not web)
        element = wait_for(lambda: browser.element('[data-smoke-upload]'), "upload field")
        browser.remote("POST", f"/element/{element}/value", {"text": str(path)})

    click('[data-action="nav-discover"]', "nav.discover")
    click('[data-action="open-import"]', "import.article.import_text")
    click('[data-action="import-file"]', "import.article.local_file")
    if web:
        choose_web_language(browser, "#import-language", "en")
    else:
        click('', "language.learning_language")
        click('', "language.name.en")
    upload(corrupt_file)
    wait_for(lambda: visible(CATALOG["import.article.epub_unreadable"]), "malformed EPUB reported")
    upload(book_file)
    wait_for(lambda: visible(CATALOG["import.article.epub_chapter"]), "EPUB chapters shown")
    if web:
        assert browser.run("return document.querySelector('#article-import button[type=submit]').disabled;")
        assert browser.run("return Array.from(document.querySelector('#import-chapter').options, item => item.label).slice(1);") == ["Earlier page", "Evening reading"]
        browser.run("""
            const field = document.querySelector('#import-chapter');
            field.value = '1';
            field.dispatchEvent(new Event('change', {bubbles: true}));
        """)
    else:
        click('', "import.article.choose_chapter")
        wait_for(lambda: visible("Earlier page"), "image title used as a chapter label")
        assert not visible("distant"), "picker exposed an unsupported chapter path"
        flutter_click(browser, "Evening reading")
        wait_for(lambda: label_point(browser, CATALOG["import.article.choose_article_file"], button=True),
                 "file chooser remains a separate button after selecting a chapter")
    capture("epub-chapters-wide")
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait EPUB chooser")
        capture("epub-chapters-portrait")
    click('#article-import button[type=submit]', "import.article.title", button=not web)
    match = wait_for(lambda: next((lesson for lesson in browser.engine("library")["lessons"]
                                  if lesson["title"] == "Evening reading"), None), "saved EPUB chapter")
    wait_for(lambda: visible("Evening reading"), "selected EPUB chapter opened")
    article = browser.engine("loadArticle", {"articleId": match["id"]})
    assert article["body"] == "Read at home."
    assert article["lesson"]["author"] == "Typologue fixture"
    assert article["origin"] == {"kind": "file", "filename": book_file.name, "chapter": "EPUB/chapters/second chapter.xhtml"}
    assert "Another chapter" not in article["body"]
    print(f"{frontend} EPUB import: invalid container recovery, spine order, chosen chapter and offline source", flush=True)


def check_article_revisions(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"

    def click(selector, key, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, CATALOG[key], button=button)

    def visible(text):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", text)
        return label_point(browser, text)

    def capture(name):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{name}.png")

    def replace_text(selector, key, previous, replacement):
        click(selector, key)
        wait_for(lambda: browser.run("return document.activeElement?.value === arguments[0];", previous),
                 "focus the original text in the revision editor")
        browser.chord("\ue009", "a")
        wait_for(lambda: browser.run("""
            const field = document.activeElement;
            return field?.selectionStart === 0 && field?.selectionEnd === field?.value.length;
        """), "select all text in the revision editor")
        browser.keys(replacement)
        wait_for(lambda: browser.run("return document.activeElement?.value === arguments[0];", replacement),
                 "replace the text in the revision editor")

    click('[data-action="nav-discover"]', "nav.discover")
    click('[data-action="open-import"]', "import.article.import_text")
    click('#import-title', "import.article.article_title")
    browser.keys("Original source")
    if web:
        choose_web_language(browser, "#import-language", "en")
    else:
        click('', "language.learning_language")
        click('', "language.name.en")
    click('#import-text', "import.article.original")
    browser.keys("First sentence.")
    click('#article-import button[type=submit]', "import.article.title", button=not web)
    wait_for(lambda: visible("Original source"), "original revision opened")
    article = next(item for item in browser.engine("library")["lessons"] if item["title"] == "Original source")
    article_id = article["id"]
    old = {"trackId": "en-zh-CN", "lessonId": article_id, "revision": article["revision"]}
    browser.run("""
        const articleId = arguments[0];
        const bridge = window.__TAURI__;
        const gate = window.typologueRevisionLookup = {bridge};
        function sense(headword, gloss) {
            return [{headword, gloss, reading: '', source: 'editorial', entry: headword}];
        }
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            const selection = args?.request?.payload?.selection;
            if (args?.request?.operation === 'lookup' && selection?.lessonId === articleId) {
                if (selection.revision === 1 && !gate.release) {
                    return new Promise(resolve => {
                        gate.release = () => {
                            resolve(sense('First', 'Earlier revision lookup'));
                            setTimeout(() => gate.released = true, 0);
                        };
                    });
                }
                if (selection.revision === 2) {
                    return Promise.resolve(sense('Another', 'Current revision lookup'));
                }
            }
            return bridge.core.invoke(command, args);
        }}};
    """, article_id)
    click('[data-action="start"]', "practice.begin", button=not web)
    wait_for(lambda: visible(CATALOG["practice.focus.title"]), "original practice opened")
    wait_for(lambda: browser.run("return !!typologueRevisionLookup.release;"), "lookup held in the original revision")
    if not web:
        wait_for(lambda: browser.run("return document.activeElement?.tagName !== 'INPUT'"), "import field released")
        time.sleep(.2)
    browser.keys("f")
    wait_for(lambda: browser.engine("open", old)["checkpoint"]["typed"] == "f", "original checkpoint")
    partial = browser.engine("open", old)["checkpoint"]
    click('[data-action="nav-practice"]', "nav.practice")
    wait_for(lambda: visible("Original source"), "source shown in Practice")
    wait_for(lambda: visible(CATALOG["history.title"]), "local practice history")
    can_pause = browser.engine("library").get("canPausePracticeSessions")
    parked = browser.engine("open", old)
    assert_practice_position(partial, parked["checkpoint"], 1 if can_pause else 0)
    if can_pause:
        assert parked["session"]["status"] == "paused", parked["session"]
    capture("practice-history-wide")
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait Practice")
        capture("practice-history-portrait")
    click(f'[data-edit-lesson="{article_id}"]', "import.article.edit", button=not web)
    wait_for(lambda: visible(CATALOG["import.article.edit_help"]), "revision editor")
    capture("article-revision-wide" if widescreen_only else "article-revision-portrait")
    replace_text('#import-title', "import.article.article_title", "Original source", "Edited source")
    replace_text('#import-text', "import.article.original", "First sentence.", "Another sentence.")
    click('#article-import button[type=submit]', "import.article.save_revision", button=not web)
    wait_for(lambda: visible("Edited source"), "new revision opened")
    latest = browser.engine("loadArticle", {"articleId": article_id})
    assert latest["revision"] == 2 and latest["body"] == "Another sentence.", latest
    assert browser.engine("open", old)["checkpoint"] == parked["checkpoint"]
    click('[data-action="start"]', "practice.begin", button=not web)
    wait_for(lambda: visible(CATALOG["practice.focus.title"]), "new revision enters Study")
    if not widescreen_only:
        click('[data-action="tab-word"]', "practice.word_tab", button=not web)
    wait_for(lambda: visible("Current revision lookup"), "the new revision shows its own lookup")
    browser.run("typologueRevisionLookup.release();")
    wait_for(lambda: browser.run("return typologueRevisionLookup.released;"), "the earlier lookup replies in new Study")
    time.sleep(.25)
    assert visible("Current revision lookup") and not visible("Earlier revision lookup")
    browser.run("window.__TAURI__ = typologueRevisionLookup.bridge; delete window.typologueRevisionLookup;")
    click('[data-action="nav-practice"]', "nav.practice")
    wait_for(lambda: visible(CATALOG["import.article.earlier_revision"].replace("{revision, number}", "1")),
             "earlier revision identified")
    if web:
        browser.click(f'[data-lesson="{article_id}"][data-revision="1"]')
    else:
        flutter_click(browser, "Original source", button=True)
    wait_for(lambda: visible(CATALOG["practice.focus.title"]), "earlier revision resumed")
    resumed = browser.engine("open", old)
    assert_practice_position(parked["checkpoint"], resumed["checkpoint"], 1 if can_pause else 0)
    if can_pause:
        assert resumed["session"]["status"] == "inProgress", resumed["session"]

    browser.keys("irst ")
    between = wait_for(
        lambda: state if (state := browser.engine("open", old)["checkpoint"])["unit"] == 2 else None,
        "space advances to the next word of the original revision",
    )
    assert between["accepted"] == resumed["checkpoint"]["accepted"] + 5, between
    assert visible(CATALOG["practice.focus.title"])
    browser.keys("sentence")
    completed = wait_for(
        lambda: state if (state := browser.engine("open", old)["checkpoint"])["complete"] else None,
        "finish the original revision in Study after the space",
    )
    assert completed["errors"] == 0 and not completed.get("skipped"), completed
    click('[data-action="nav-practice"]', "nav.practice")
    row = f'[data-action="lesson"][data-lesson="{article_id}"][data-revision="1"]'
    earlier = CATALOG["import.article.earlier_revision"].replace("{revision, number}", "1")
    row_label = f'{CATALOG["review.open"]}, Original source, {earlier}'
    if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
        focus_x11_window(*browser.run("return [innerWidth, innerHeight];"))
        wait_for(lambda: browser.run("return document.hasFocus();"), "focus the resized practice window")
    tab_to(browser, web, row, row_label, reverse=not web and not widescreen_only, exact=True, max_steps=40)
    if web:
        assert browser.run("return document.activeElement.getAttribute('aria-label');") == row_label
    else:
        assert browser.run("""
            let control = document.activeElement;
            while (control?.shadowRoot?.activeElement) control = control.shadowRoot.activeElement;
            return control?.matches('[role="button"]') && !control.parentElement.closest('[role="button"]');
        """), "the focused lesson action is a single button for the earlier revision"
    scroll_focused_action(browser, web, 64, either_direction=True)
    offset = focused_top(browser)
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, web, '[data-action="review-back"]', CHINESE["back"])
             and visible("First sentence."), "open the earlier review with Back focused")
    layout = "wide" if widescreen_only else "portrait"
    capture(f"article-revision-review-{layout}")
    browser.keys("\ue007")
    wait_for(lambda: has_keyboard_focus(browser, web, row, row_label, exact=True)
             and abs(focused_top(browser) - offset) <= 2, "restore the earlier review button and its scroll position")
    capture(f"article-revision-review-return-{layout}")
    assert browser.engine("open", old)["checkpoint"] == completed
    print(f"{frontend} article revisions: edited source, pinned lookup, original checkpoint, dated history and exact review return", flush=True)


def check_korean_pilot(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "\ub3c4\uc11c\uad00\uc5d0 \uac00\uc694"
    lesson_id = "korean-library-dialogue"
    selection = {"trackId": "ko-zh-CN", "lessonId": lesson_id, "revision": 1}
    only_korean = {track["target"] for track in browser.engine("library")["tracks"]} == {"ko"}

    def visible(message):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", message)
        return label_point(browser, message)

    if only_korean:
        wait_for(lambda: visible(title), "dialogue in the only installed learning language")
    if web:
        if not only_korean:
            choose_web_language(browser, "#learning-select", "ko")
        browser.click(f'[data-lesson="{lesson_id}"]')
    else:
        if not only_korean:
            flutter_click(browser, CATALOG["language.name.ja"], button=True)
            flutter_click(browser, CATALOG["language.name.ko"])
        flutter_click(browser, title, button=True)
    wait_for(lambda: visible(title), "Korean dialogue")
    study = browser.engine("open", selection)
    assert len(study["lesson"]["sentences"]) == 4 and study["hasAudio"] is False, study
    assert set(study["lesson"]["summary"]["translations"]) == {"zh-CN", "en", "ja"}
    speakers = [line["speaker"] for line in study["lesson"]["sentences"]]
    assert len(set(speakers)) == 2

    if web:
        browser.click('[data-action="start"]')
    else:
        flutter_click(browser, CATALOG["practice.begin"], button=True)
    wait_for(lambda: visible(CATALOG["practice.focus.title"]), "Korean pilot typing")
    time.sleep(.2)
    browser.screenshot(snapshots / f"{frontend}-korean-pilot-wide.png")
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait Korean pilot")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-korean-pilot-portrait.png")

    for index, sentence in enumerate(study["lesson"]["sentences"]):
        for unit in sentence["units"]:
            if unit["keys"]:
                browser.keys(unit["keys"][0])
        wait_for(lambda: browser.engine("open", selection)["checkpoint"]["sentence"] == index + 1,
                 f"completed Korean sentence {index + 1}")
    complete = browser.engine("open", selection)["checkpoint"]
    assert complete["complete"] and complete["errors"] == 0, complete
    print(f"{frontend}: completed all four Korean dialogue lines with hardware input", flush=True)


def check_krdict(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "Korean Dictionary"
    source = "National Institute of Korean Language, Korean Basic Dictionary"
    text = "\uac00\ubc29 \uc8fc\uc138\uc694."
    chinese_gloss = "\u5305\uff0c\u80cc\u5305\uff0c\u63d0\u5305"
    english_gloss = "A container for storing"

    def click(selector, key, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, CATALOG[key], button=button)

    def visible(value):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", value)
        return label_point(browser, value)

    assert browser.engine("library")["packRevision"] >= 6, "bundle KRDict pack revision 6 or newer"
    click('[data-action="nav-discover"]', "nav.discover")
    click('[data-action="open-import"]', "import.article.import_text")
    click('#import-title', 'import.article.article_title')
    browser.keys(title)
    if web:
        choose_web_language(browser, "#import-language", "ko")
    else:
        flutter_click(browser, CATALOG['language.learning_language'])
        flutter_click(browser, CATALOG['language.name.ko'])
    click('#import-text', 'import.article.original')
    wait_for(lambda: browser.run("""
        return document.activeElement instanceof HTMLInputElement ||
            document.activeElement instanceof HTMLTextAreaElement;
    """), "Korean import is focused")
    browser.run("""
        const field = document.activeElement;
        field.value = arguments[0];
        field.dispatchEvent(new InputEvent('input', {
            data: arguments[0], inputType: 'insertFromPaste', bubbles: true,
        }));
    """, text)
    click('#article-import button[type=submit]', 'import.article.title', button=True)
    click('[data-action="start"]', 'practice.begin', button=True)
    wait_for(lambda: visible(chinese_gloss) and visible(source), "Chinese KRDict gloss and credit")
    browser.screenshot(snapshots / f"{frontend}-krdict-wide.png")
    article = next(row for row in browser.engine('library')['lessons'] if row['title'] == title)
    selection = {'lessonId': article['id'], 'revision': article['revision'], 'trackId': 'ko-zh-CN'}
    original = browser.engine('open', selection)['checkpoint']

    if web:
        choose_web_language(browser, '#sentence-reference', 'en')
    else:
        flutter_click(browser, CATALOG['language.name.zh'])
        flutter_click(browser, CATALOG['language.name.en'])
    wait_for(lambda: visible(english_gloss) and visible(source), "English KRDict gloss and credit")
    selection['trackId'] = 'ko-en'
    assert browser.engine('open', selection)['checkpoint'] == original

    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait Korean lookup")
        click('[data-action="tab-word"]', 'practice.word_tab')
        if web:
            browser.run("document.querySelector('section.words').scrollIntoView({block:'center'});")
        else:
            browser.run("""
                document.elementFromPoint(370, 660).dispatchEvent(new WheelEvent('wheel', {
                    bubbles: true, clientX: 370, clientY: 660, deltaY: 440,
                }));
            """)
        wait_for(lambda: visible(english_gloss) and visible(source), "portrait KRDict gloss and credit")
        browser.screenshot(snapshots / f"{frontend}-krdict-portrait.png")
    print(f"{frontend} KRDict: Korean sentence, Chinese and English glosses, and source attribution", flush=True)


def check_english_dictionary(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    pack = browser.engine("library")
    assert pack["packRevision"] >= 20
    lesson = next(row for row in pack["lessons"] if row["id"] == "voa-level-1-lesson-2")
    original = {"trackId": "en-zh-CN", "lessonId": lesson["id"], "revision": lesson["revision"]}
    lines = browser.engine("open", original)["lesson"]["sentences"]
    text = "\n".join(row["text"] for row in lines if row["text"] in ("Who's your friend?", "I have to go now."))
    title = "VOA Lesson 2 excerpt"
    article = browser.engine("importArticle", {
        "requestId": "english-dictionary-excerpt", "language": "en", "title": title,
        "source": {"kind": "text", "text": text},
    })
    selection = article["selection"]
    study = browser.engine("beginPractice", {"selection": selection, "sessionId": "english-dictionary", "inputProfile": {}})
    keys = study.get("inputKeys") or [[unit["keys"] for unit in row["units"]]
                                      for row in study["lesson"]["sentences"]]
    checkpoint = study["checkpoint"]
    while not checkpoint["complete"]:
        key = keys[checkpoint["sentence"]][checkpoint["unit"]][0][len(checkpoint["typed"])]
        result = browser.engine("input", {"selection": selection, "sequence": checkpoint["sequence"], "key": key})
        assert not result["rejected"] and result["checkpoint"]["sequence"] > checkpoint["sequence"]
        checkpoint = result["checkpoint"]

    words = {row["sense"]["entry"]: row for row in browser.engine("reviewVocabulary", selection)
             if row["sense"]["source"] == "ecdict"}
    friend = words["friend:1"]
    edition = friend["sense"]["classifications"]["edition"]
    assert edition.startswith("ECDICT ")
    for entry, value, label in (("go:1", "verb", "vi."), ("go:3", "noun", "n."), ("friend:1", "noun", "n.")):
        assert words[entry]["sense"]["classifications"] == {
            "edition": edition, "tags": [{"axis": "partOfSpeech", "value": value, "sourceTag": label}],
        }

    def neighborhood(entry, surface):
        return browser.engine("listLexicalRelations", {
            "trackId": selection["trackId"], "sense": {"source": "ecdict", "entry": entry}, "surface": surface,
        })

    def forms(entry, surface):
        return neighborhood(entry, surface)["links"]

    assert not forms("go:3", "go") and not forms("go:1", "town")
    inflections = forms("go:1", "Go")
    assert {row["form"] for row in inflections} == {"going", "went", "gone", "goes"}
    assert all(row["kind"] == "inflection" and row["evidence"]["edition"] == edition for row in inflections)
    assert next(row for row in inflections if row["form"] == "went")["evidence"]["locator"] == "exchange[2]"
    for group, expected, excluded in (("verb", "go:1", "go:3"), ("noun", "go:3", "go:1")):
        page = browser.engine("listArticleElements", {"selection": selection, "kind": "word", "wordGroup": group})
        entries = {row["target"]["sense"]["entry"] for row in page["choices"] if row["target"].get("sense")}
        assert expected in entries and excluded not in entries, entries

    cmudict = pack["packRevision"] >= 23
    if cmudict:
        friend_pronunciation, = neighborhood("friend:1", "Friend")["pronunciations"]
        assert friend_pronunciation["phones"] == "F R EH1 N D"
        evidence = friend_pronunciation["evidence"]
        cmu_edition = evidence["edition"]
        assert cmu_edition.startswith("CMUdict ") and evidence["source"] == "cmudict"
        assert evidence["entry"] == "friend" and evidence["locator"] == "cmudict.dict:45238"
        variants = neighborhood("your:1", "your")["pronunciations"]
        assert [row["phones"] for row in variants] == ["Y AO1 R", "Y UH1 R"]
        assert [row["evidence"]["entry"] for row in variants] == ["your", "your(2)"]
        assert neighborhood("go:1", "go")["pronunciations"] == neighborhood("go:3", "Go")["pronunciations"]
        assert "pronunciations" not in neighborhood("go:1", "town")
        assert "pronunciations" not in neighborhood("go:999", "go")

    exams = pack["packRevision"] >= 21
    if exams:
        go = words["go:3"]
        assignments = go["sense"]["levelAssignments"]
        assert assignments == words["go:1"]["sense"]["levelAssignments"]
        assert {row["levelId"] for row in assignments} == {"gk", "ielts", "zk"}
        ielts = next(row for row in assignments if row["levelId"] == "ielts")
        assert ielts["source"] == "ecdict" and ielts["status"] == "estimated"
        assert ielts["edition"] == edition and ielts["locator"] == "tag=ielts (go)"
        assert {row["levelId"] for row in friend["sense"]["levelAssignments"]} == {"gk", "zk"}
        exact = {key: ielts[key] for key in ("source", "revision", "levelId", "status")}
        level_key = json.dumps(list(exact.values()), separators=(",", ":"))
        exam_label = f"{ielts['label']['zh-CN']} \u00b7 {CATALOG['review.classification.estimated']}"
        for scope in ("article", "studied"):
            request = {"selection": selection, "kind": "word", "wordGroup": "noun", "scope": scope, "level": exact}
            page = browser.engine("listArticleElements", request)
            assert any(row["levelId"] == "ielts" for row in page["levelOptions"])
            entries = {row["target"]["sense"]["entry"] for row in page["choices"] if row["target"].get("sense")}
            assert "go:3" in entries and not {"go:1", "friend:1"} & entries, entries
            assert not browser.engine("listArticleElements", {
                **request, "level": {**exact, "status": "mapped"},
            })["choices"]

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0] + ':not(:disabled)');", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def visible(label):
        return browser.run("return document.body.innerText.includes(arguments[0]);", label) if web else label_point(browser, label)

    def select_level(selector, opener, value, caption):
        if web:
            wait_for(lambda: browser.run("""
                const [selector, value] = arguments;
                const select = document.querySelector(selector);
                if (!select || select.disabled || !Array.from(select.options).some(option => option.value === value)) return false;
                select.value = value;
                select.dispatchEvent(new Event('change', {bubbles: true}));
                return true;
            """, selector, value), caption)
        else:
            def menu_option():
                state = browser.run("""
                    const items = [...document.querySelectorAll('flt-semantics[role="menuitem"]')];
                    const item = items.find(node => (node.getAttribute('aria-label') || node.textContent || '')
                        .includes(arguments[0]));
                    const rect = item?.getBoundingClientRect();
                    return {
                        open: items.length > 0 || !!document.querySelector('flt-semantics[role="menu"]'),
                        point: rect?.width && rect.height
                            ? [Math.round(rect.x + rect.width / 2), Math.round(rect.y + rect.height / 2)] : null,
                    };
                """, caption)
                if not state["open"] and (point := label_point(browser, opener)):
                    x, y = point
                    browser.pointer(x, y + 33 if selector.startswith("#review-") else y)
                    time.sleep(.2)
                return state["point"]
            point = wait_for(menu_option, caption)
            browser.pointer(*point)
            wait_for(lambda: browser.run("return !document.querySelector('flt-semantics[role=menuitem]');"), "level menu closes")

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"], button=True)
        flutter_click(browser, CHINESE["english"], button=True)
    row = f'[data-action="lesson"][data-lesson="{selection["lessonId"]}"]'
    detail = f'[data-action="review-word-detail"][data-word-id="{friend["id"]}"]'
    detail_label = CATALOG["a11y.view_item"].format(item="friend")
    layouts = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in layouts:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "English review viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        if web:
            click(row, title)
        else:
            flutter_click(browser, CATALOG["review.open"], button=True)
        click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
        click('[data-action="review-noun-filter"]', CATALOG["review.classification.noun"])
        wait_for(lambda: visible(friend["sense"]["gloss"]) and not visible(words["go:1"]["sense"]["gloss"]),
                 "noun filter distinguishes the original ECDICT senses")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-english-nouns-{layout}.png")
        click(detail, detail_label)
        wait_for(lambda: visible("friends") and visible(edition) and visible("exchange[1]"),
                 "the Word Detail shows the published inflection with its citation")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-english-inflection-{layout}.png")
        if cmudict:
            wait_for(lambda: visible("F R EH1 N D") and visible(cmu_edition)
                     and visible(friend["sense"]["reading"]), "CMUdict and the original ECDICT reading")
            browser.screenshot(snapshots / f"{frontend}-cmudict-detail-{layout}.png")
        if layout == "wide":
            favorite = CATALOG["a11y.favorite_word"].format(word="friend")
            click('[data-action="personal-word-favorite"]:enabled', favorite, button=False)
            saved = wait_for(lambda: browser.engine("listSavedItems", {"filter": "word"})["items"], "saved English noun")
            metadata = saved[0]["snapshot"]["classifications"]
            assert metadata["source"] == "ecdict"
            assert {key: metadata[key] for key in ("edition", "tags")} == friend["sense"]["classifications"]
            assert browser.engine("listSavedItems", {"filter": "word", "partOfSpeech": "noun"})["items"] == saved
            assert not browser.engine("listSavedItems", {"filter": "word", "partOfSpeech": "verb"})["items"]
            if exams:
                assert saved[0]["snapshot"]["levelAssignments"] == friend["sense"]["levelAssignments"]
                sentence, unit = go["occurrences"][0]
                target = {"kind": "word", "selection": selection, "sentence": sentence, "unit": unit,
                          "sense": {"source": "ecdict", "entry": "go:3"}}
                favorite = browser.engine("editPersonalItem", {"target": target, "expectedVersion": 0,
                    "mutationId": "english-exam-go-favorite", "action": "setFavorite", "favorite": True})
                filtered = browser.engine("listSavedItems", {"filter": "word", "partOfSpeech": "noun", "level": exact})
                assert [item["id"] for item in filtered["items"]] == [favorite["itemId"]]
                assert filtered["items"][0]["snapshot"]["levelAssignments"] == assignments
                assert {row["levelId"] for row in filtered["levelOptions"]} == {"gk", "ielts", "zk"}
                assert not browser.engine("listSavedItems", {"filter": "word", "partOfSpeech": "verb", "level": exact})["items"]
        if exams:
            click('[data-action="review-word-back"]', CATALOG["common.back"], button=False)
            select_level("#review-level-word-exam", CATALOG["review.classification.exam"], level_key, exam_label)
            wait_for(lambda: visible(go["sense"]["gloss"]) and not visible(friend["sense"]["gloss"])
                     and not visible(words["go:1"]["sense"]["gloss"]), "IELTS noun review includes only the noun sense")
            browser.screenshot(snapshots / f"{frontend}-english-exam-review-{layout}.png")
            select_level("#review-level-word-exam", CATALOG["review.classification.exam"], "", CATALOG["common.all"])
            click('[data-action="personal-elements"]', CATALOG["review.language_elements"], button=False)
            select_level("#personal-level-word", CATALOG["language_elements.level"], level_key, exam_label)
            wait_for(lambda: visible(go["sense"]["gloss"]) and not visible(friend["sense"]["gloss"]),
                     "Language Elements applies the selected exam")
            click('[data-personal="word-group"][data-word-group="noun"]', CATALOG["language_elements.noun"])
            wait_for(lambda: visible(go["sense"]["gloss"]) and not visible(friend["sense"]["gloss"])
                     and not visible(words["go:1"]["sense"]["gloss"]), "Language Elements shows IELTS noun senses")
            browser.screenshot(snapshots / f"{frontend}-english-exam-elements-{layout}.png")
            click('[data-action="nav-favorites"]', CATALOG["nav.favorites"])
            select_level("#personal-level-word", CATALOG["language_elements.level"], level_key, exam_label)
            wait_for(lambda: visible(go["sense"]["gloss"]) and not visible(friend["sense"]["gloss"]),
                     "IELTS Favorites uses the saved mapping")
            browser.screenshot(snapshots / f"{frontend}-english-exam-favorites-{layout}.png")
            if cmudict:
                wait_for(lambda: visible("G OW1") and visible(cmu_edition), "CMUdict on a favorite word")
                browser.screenshot(snapshots / f"{frontend}-cmudict-favorite-{layout}.png")
        click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    if pack["packRevision"] >= 32:
        inflected = browser.engine("importArticle", {
            "requestId": "english-published-inflections", "language": "en", "title": "Published inflections",
            "source": {"kind": "text", "text": "Mina booked a room. She went home."},
        })["selection"]
        lines = browser.engine("open", inflected)["lesson"]["sentences"]
        for sentence, surface, expected, excluded in (
            (0, "booked", "book:2", "book:1"),
            (1, "went", "go:1", "go:3"),
        ):
            unit = next(index for index, token in enumerate(lines[sentence]["units"]) if token["text"] == surface)
            address = {"selection": inflected, "sentence": sentence, "unit": unit}
            senses = browser.engine("lookup", address)
            matched = next(row for row in senses if row["source"] == "ecdict" and row["entry"] == expected)
            assert matched["reading"] == "", matched
            assert not any(row["entry"] == excluded for row in senses), senses
            cards = browser.engine("contextualSentenceCards", {
                "selection": inflected, "reference": "zh-CN", "sentence": sentence,
            })[0]
            card = next(row for row in cards["words"] if row["span"] == [unit, unit + 1])
            assert any(row["entry"] == expected for row in card["senses"]), card
        booked = neighborhood("book:2", "booked")
        assert booked["pronunciations"][0]["phones"] == "B UH1 K T", booked
        assert booked["pronunciations"][0]["evidence"]["entry"] == "booked", booked
        assert any(link["form"] == "book" and link["evidence"]["locator"] == "word"
                   for link in booked["links"] if link.get("form")), booked
        filtered = browser.engine("listArticleElements", {"selection": inflected, "kind": "word", "wordGroup": "verb"})
        assert {"book:2", "go:1"} <= {row["target"]["sense"]["entry"] for row in filtered["choices"]
                                       if row["target"].get("sense")}, filtered
        print(f"{frontend}: indexed English inflections keep sense, surface audio evidence, and review anchors", flush=True)
    print(f"{frontend}: English sense-level filters, cited inflections, and durable favorite metadata", flush=True)
    if exams:
        print(f"{frontend}: ECDICT exam estimates in Review, Language Elements, and Favorites", flush=True)
    if cmudict:
        print(f"{frontend}: exact-spelling CMUdict variants and source evidence in Word Detail and Favorites", flush=True)


def check_word_group_options(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    library = browser.engine("library")
    revision = library["packRevision"]
    modern = revision >= 20
    track = "en-zh-CN"

    def bundled_lesson(lesson_id):
        lesson = next(row for row in library["lessons"] if row["id"] == lesson_id)
        return {"trackId": track, "lessonId": lesson_id, "revision": lesson["revision"]}

    def excerpt(lesson_id, title, sentences):
        lines = browser.engine("open", bundled_lesson(lesson_id))["lesson"]["sentences"]
        source = "\n".join(dict.fromkeys(row["text"] for row in lines if row["text"] in sentences))
        assert set(source.splitlines()) == set(sentences), source
        return browser.engine("importArticle", {
            "requestId": lesson_id + "-groups", "language": "en", "title": title,
            "source": {"kind": "text", "text": source},
        })["selection"]

    def practice(selection, *, finish=True):
        study = browser.engine("beginPractice", {
            "selection": selection, "sessionId": selection["lessonId"] + "-groups", "inputProfile": {},
        })
        keys = study.get("inputKeys") or [[unit["keys"] for unit in line["units"]]
                                         for line in study["lesson"]["sentences"]]
        checkpoint = study["checkpoint"]
        while not checkpoint["complete"]:
            key = keys[checkpoint["sentence"]][checkpoint["unit"]][0][len(checkpoint["typed"])]
            result = browser.engine("input", {"selection": selection, "sequence": checkpoint["sequence"], "key": key})
            assert not result["rejected"] and result["checkpoint"]["sequence"] > checkpoint["sequence"]
            checkpoint = result["checkpoint"]
            if not finish:
                break
        return checkpoint

    if modern:
        other_article = excerpt("voa-level-1-lesson-1", "VOA Lesson 1 excerpt", ["Nice to meet you."])
        practice(other_article, finish=False)
        title = "VOA Lesson 2 excerpt"
        selection = excerpt("voa-level-1-lesson-2", title, ["Who's your friend?", "I have to go now."])
    else:
        selection = bundled_lesson("voa-welcome")
        title = next(row["title"] for row in library["lessons"] if row["id"] == selection["lessonId"])
    checkpoint = practice(selection)

    def elements(kind="word", **filters):
        return browser.engine("listArticleElements", {"selection": selection, "kind": kind, "restore": False, **filters})

    def ecdict_entries(page):
        return {sense["entry"] for row in page["choices"] if (sense := row["target"].get("sense"))
                and sense["source"] == "ecdict"}

    expected = ["noun", "verb", "adjective"] if modern else []
    article = elements()
    assert len(article["wordGroupOptions"]) == len(expected) and set(article["wordGroupOptions"]) == set(expected), article
    for scope in ("article", "studied"):
        for group in ("noun", "verb", "placeName"):
            page = elements(scope=scope, wordGroup=group)
            assert page["wordGroupOptions"] == article["wordGroupOptions"], page
            if group == "placeName" or not modern:
                assert not page["choices"], page
        stale = elements(scope=scope, offset=40, pageVersion="outdated", wordGroup="noun")
        assert stale["reset"] and stale["wordGroupOptions"] == article["wordGroupOptions"], stale
        if article.get("levelOptions"):
            level = {key: article["levelOptions"][0][key] for key in ("source", "revision", "levelId", "status")}
            filtered = elements(scope=scope, wordGroup="placeName", level=level)
            assert not filtered["choices"] and filtered["wordGroupOptions"] == article["wordGroupOptions"], filtered
    assert "wordGroupOptions" not in elements(kind="grammar")
    if modern:
        nouns = ecdict_entries(elements(wordGroup="noun"))
        verbs = ecdict_entries(elements(wordGroup="verb"))
        assert {"friend:1", "go:3"} <= nouns and "go:1" not in nouns, nouns
        assert "go:1" in verbs and not {"friend:1", "go:3"} & verbs, verbs
        studied = ecdict_entries(elements(scope="studied", wordGroup="verb"))
        assert any(entry.startswith("meet:") for entry in studied), studied

    all_words = CATALOG["language_elements.all_words"]
    noun_label = CATALOG["language_elements.noun"]
    other_label = CATALOG["language_elements.other_groups"]
    verb_label = CATALOG["review.classification.verb"]
    adjective_label = CATALOG["review.classification.adjective"]
    group_selector = '[data-personal="word-group"][data-word-group="{}"]'
    other_selector = "#personal-other-word-group"

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0] + ':not(:disabled)');", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def shows_word(word):
        if web:
            return browser.run("""
                return Array.from(document.querySelectorAll('[data-personal="choose"] strong, .personal-detail h2'))
                    .some(node => node.textContent === arguments[0]);
            """, word)
        return label_point(browser, word)

    def select_verb():
        if web:
            options = browser.run("""
                return Array.from(document.querySelector(arguments[0]).options, option => option.value);
            """, other_selector)
            assert options[0] == "" and set(options[1:]) == {"verb", "adjective"}, options
            browser.run("""
                const select = document.querySelector(arguments[0]);
                select.value = 'verb';
                select.dispatchEvent(new Event('change', {bubbles: true}));
            """, other_selector)
            return

        def menu_items():
            return browser.run("""
                return [...document.querySelectorAll('flt-semantics[role="menuitem"]')].map(node =>
                    (node.getAttribute('aria-label') || node.textContent || '').trim());
            """)
        flutter_click(browser, other_label)
        items = wait_for(lambda: (items := menu_items()) and any(verb_label in item for item in items) and items,
                         "supported Flutter word group menu items")
        assert all(any(label in item for item in items) for label in (all_words, verb_label, adjective_label)), items
        assert all(CATALOG["review.classification.placeName"] not in item for item in items), items
        flutter_click(browser, verb_label)
        wait_for(lambda: not menu_items(), "Flutter word group menu closes")

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"], button=True)
        flutter_click(browser, CHINESE["english"], button=True)
    layouts = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in layouts:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "word group options viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        if web:
            click(f'[data-action="lesson"][data-lesson="{selection["lessonId"]}"]', title)
        else:
            flutter_click(browser, CATALOG["review.open"], button=True)
        click('[data-action="personal-elements"]', CATALOG["review.language_elements"], button=False)
        wait_for(lambda: browser.run("return !!document.querySelector(arguments[0] + ':not(:disabled)');",
                                     group_selector.format("all")) if web else label_point(browser, all_words, button=True),
                 "All words in Language Elements")

        if not modern:
            if web:
                groups = browser.run("""
                    return [...document.querySelectorAll('.personal-word-groups [data-word-group]')]
                        .map(node => node.dataset.wordGroup);
                """)
                assert groups == ["all"] and not browser.run("return !!document.querySelector(arguments[0]);", other_selector), groups
            else:
                demonstrative = CATALOG["language_elements.demonstrative"]
                assert not any(label_point(browser, group, button=True) for group in (noun_label, demonstrative))
                assert not label_point(browser, other_label)
            browser.screenshot(snapshots / f"{frontend}-word-group-options-legacy-{layout}.png")
        else:
            click(group_selector.format("noun"), noun_label)
            wait_for(lambda: shows_word("friend"), "friend in the noun results")
            select_verb()
            wait_for(lambda: shows_word("go") and not shows_word("friend"), "go in the verb results")
            scope_selector = '[data-personal="scope"][data-scope="{}"]'
            click(scope_selector.format("studied"), CATALOG["favorites.studied_articles"])
            wait_for(lambda: shows_word("meet") and not shows_word("friend"), "verbs across studied articles")
            if web:
                assert browser.run("return document.querySelector(arguments[0]).value === 'verb';", other_selector)
            browser.screenshot(snapshots / f"{frontend}-word-group-options-{layout}.png")
            click(scope_selector.format("article"), CATALOG["favorites.current_article"])
            wait_for(lambda: shows_word("go") and not shows_word("friend") and not shows_word("meet"),
                     "current article retains the selected verb group")
            click(group_selector.format("all"), all_words)
        click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    print(f"{frontend}: word groups reflect installed English dictionary metadata (pack revision {revision})", flush=True)


def check_wordnet(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    library = browser.engine("library")
    assert library["packRevision"] >= 25
    track = "en-zh-CN"
    assert browser.engine("getStudyPreferences", {"language": "en"})["effectiveReferenceLanguages"] == ["zh-CN"]
    lesson = next(row for row in library["lessons"] if row["id"] == "voa-level-1-lesson-2")
    original = {"trackId": track, "lessonId": lesson["id"], "revision": lesson["revision"]}
    lines = browser.engine("open", original)["lesson"]["sentences"]
    text = next(line["text"] for line in lines if line["text"] == "Who's your friend?")
    title = "VOA Lesson 2 word relations"
    article = browser.engine("importArticle", {"requestId": "wordnet-voa-friend", "language": "en",
        "title": title, "source": {"kind": "text", "text": text}})
    selection = article["selection"]
    study = browser.engine("beginPractice", {"selection": selection, "sessionId": "wordnet", "inputProfile": {}})
    keys = study.get("inputKeys") or [[unit["keys"] for unit in line["units"]]
                                      for line in study["lesson"]["sentences"]]
    checkpoint = study["checkpoint"]
    while not checkpoint["complete"]:
        key = keys[checkpoint["sentence"]][checkpoint["unit"]][0][len(checkpoint["typed"])]
        result = browser.engine("input", {"selection": selection, "sequence": checkpoint["sequence"], "key": key})
        assert not result["rejected"] and result["checkpoint"]["sequence"] > checkpoint["sequence"]
        checkpoint = result["checkpoint"]

    friend = next(row for row in browser.engine("reviewVocabulary", selection)
                  if row["sense"]["source"] == "ecdict" and row["sense"]["entry"] == "friend:1")

    def relations(source, entry, surface):
        return browser.engine("listLexicalRelations", {"trackId": track, "surface": surface,
            "sense": {"source": source, "entry": entry}})

    neighborhood = relations("ecdict", "friend:1", "Friend")
    definitions = neighborhood["englishDefinitions"]
    definition = definitions[0]
    entry = "friend%1:18:00::"
    edition = "Princeton WordNet 3.1"
    assert definition["entry"] == entry and definition["source"] == "wordnet", definitions
    assert definition["partOfSpeech"] == "noun" and definition["evidence"]["edition"] == edition, definition
    citation = f"index.sense {entry}"
    assert definition["evidence"]["locator"] == citation, definition
    assert len({row["entry"] for row in definitions}) == len(definitions) == 5, definitions
    assert neighborhood["referenceLanguage"] == "zh-CN"
    assert "englishDefinitions" not in relations("ecdict", "friend:1", "town")

    exact = relations("wordnet", entry, "friend")
    assert exact["referenceLanguage"] == "en", exact
    derivation = next(link for link in exact["links"] if link["relatedSense"]["entry"] == "friendship%1:26:00::")
    linked = derivation["relatedSense"]
    assert derivation["kind"] == "derivation" and derivation["evidence"]["locator"] == "data.noun 10132360 pointer 3"
    assert all(link["relatedSense"]["entry"] != linked["entry"]
               for link in relations("wordnet", "friend%1:18:01::", "Friend")["links"])
    antonyms = relations("wordnet", "here%1:15:00::", "here")["links"]
    antonym = next(link for link in antonyms if link["kind"] == "antonym")
    assert antonym["relatedSense"]["entry"] == "there%1:15:00::"
    assert antonym["evidence"]["locator"] == "data.noun 08506507 pointer 2"
    synonyms = relations("wordnet", "hello%1:10:00::", "hello")["links"]
    synonym = next(link for link in synonyms if link["relatedSense"]["entry"] == "hullo%1:10:00::")
    assert synonym["kind"] == "synonym" and synonym["evidence"]["locator"] == "data.noun 06645018 word 2"

    def flutter_scroll(amount):
        browser.run("""
            const x = Math.round(innerWidth * .5), y = Math.round(innerHeight * .7);
            document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                clientX: x, clientY: y, deltaY: arguments[0], bubbles: true, cancelable: true,
            }));
        """, amount)

    def click(selector, label, *, scroll=False):
        if web:
            wait_for(lambda: browser.run("const e=document.querySelector(arguments[0]);return !!e && !e.disabled;", selector), label)
            if scroll:
                browser.run("document.querySelector(arguments[0]).scrollIntoView({block:'center'});", selector)
            browser.click(selector)
        else:
            def point():
                target = label_point(browser, label, button=True)
                if target is None and scroll:
                    flutter_scroll(205)
                return target
            browser.pointer(*wait_for(point, "WordNet control " + ascii(label)))

    def check_detail(sense, evidence, kind):
        locator = evidence["locator"]
        if web:
            wait_for(lambda: browser.run("""
                const [word, gloss, edition, locator, kind] = arguments;
                const panel = document.querySelector('.personal-card .personal-form');
                const credit = kind === 'englishDefinition' ? panel?.closest('.personal-card') :
                    document.querySelector(`[data-lexical-evidence][data-lexical-kind="${kind}"]`);
                return panel?.querySelector('h2')?.textContent.trim() === word &&
                    panel?.closest('.personal-card')?.querySelector('p[lang="en"]')?.textContent.trim() === gloss &&
                    credit?.textContent.includes(edition) && credit.textContent.includes(locator);
            """, sense["headword"], sense["gloss"], edition, locator, kind), "exact WordNet detail and source")
        else:
            labels = [sense["headword"], sense["gloss"], edition, locator]
            if kind != "englishDefinition":
                labels.append(CATALOG[f"lexical_relations.{kind}"])
            wait_for(lambda: all(label_point(browser, value) for value in labels), "exact WordNet detail and source")

    click('[data-action="nav-practice"]', CATALOG["nav.practice"])
    if web:
        choose_web_language(browser, "#learning-select", "en")
    else:
        flutter_click(browser, CHINESE["japanese"], button=True)
        flutter_click(browser, CHINESE["english"], button=True)
    opener = f'[data-action="review-word-detail"][data-word-id="{friend["id"]}"]'
    back = '[data-personal="back"]'
    back_label = CATALOG["common.back"]
    definition_index = len(neighborhood["links"])
    definition_row = f'[data-english-definitions] button[data-index="{definition_index}"]'
    derivation_index = exact["links"].index(derivation)
    derivation_row = f'button[data-personal="lexical-related"][data-index="{derivation_index}"]'
    layouts = [(1320, 880, "wide")] if widescreen_only else [(1320, 880, "wide"), (430, 920, "portrait")]
    for width, height, layout in layouts:
        browser.size(width, height)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", width), "WordNet detail viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(width, height)
        click(f'[data-action="lesson"][data-lesson="{selection["lessonId"]}"]', CATALOG["review.open"])
        click('[data-action="review-tab"][data-tab="word"]', CATALOG["practice.word_tab"])
        click(opener, CATALOG["a11y.view_item"].format(item="friend"), scroll=True)
        if web:
            wait_for(lambda: browser.run("""
                const button = document.querySelector(arguments[0]);
                return button?.querySelector('.lexical-gloss')?.textContent === arguments[1] &&
                    button.parentElement.innerText.includes(arguments[2]);
            """, definition_row, definition["gloss"], citation), "WordNet definition beside original ECDICT detail")
            browser.run("document.querySelector(arguments[0]).closest('article').scrollIntoView({block:'nearest'});",
                        definition_row)
        else:
            def definition_visible():
                if label_point(browser, definition["gloss"], button=True):
                    return True
                flutter_scroll(160)
            wait_for(definition_visible, "WordNet definition beside original ECDICT detail")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-wordnet-definitions-{layout}.png")
        click(definition_row, definition["gloss"], scroll=True)
        check_detail(definition, definition["evidence"], "englishDefinition")
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-wordnet-sense-{layout}.png")
        click(derivation_row, linked["gloss"], scroll=True)
        check_detail(linked, derivation["evidence"], "derivation")
        click(back, back_label)
        check_detail(definition, definition["evidence"], "englishDefinition")
        click(back, back_label)
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", definition_row),
                     "Back returns to the original English definitions")
        else:
            wait_for(lambda: label_point(browser, definition["gloss"], button=True),
                     "Back restores the original definition row")
        click('[data-action="nav-practice"]', CATALOG["nav.practice"])

    sentence, unit = friend["occurrences"][0]
    targets = [
        {"kind": "word", "selection": selection, "sentence": sentence, "unit": unit,
         "sense": {"source": "ecdict", "entry": "friend:1"}},
        {"kind": "dictionary", "trackId": track, "surface": "friend",
         "sense": {"source": "wordnet", "entry": entry}},
    ]
    saved_ids = []
    for target, language in zip(targets, ("zh-CN", "en"), strict=True):
        item = browser.engine("getPersonalItem", target)
        assert item["snapshot"]["referenceLanguage"] == language, item
        saved = browser.engine("editPersonalItem", {"target": target, "expectedVersion": item["version"],
            "mutationId": f"wordnet-favorite-{language}", "action": "setFavorite", "favorite": True})
        saved_ids.append(saved["itemId"])
    assert saved_ids[0] != saved_ids[1]
    favorites = browser.engine("listSavedItems", {"filter": "word", "partOfSpeech": "noun"})["items"]
    assert {item["id"] for item in favorites} == set(saved_ids), favorites
    assert browser.engine("open", selection)["checkpoint"] == checkpoint
    print(f"{frontend}: exact WordNet definitions, published links, independent favorites and pinned checkpoint", flush=True)


def check_input_profiles(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    catalog = CATALOG
    def click(selector, key, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, catalog[key], button=button)
    def visible(key):
        if web:
            return browser.run("return document.body.innerText.includes(arguments[0]);", catalog[key])
        return label_point(browser, catalog[key])
    def capture(label):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-{label}.png")

    def statistics_preferences():
        return browser.engine("getStudyPreferences", {"language": "ja"})["shared"]

    def check_statistics_settings():
        initial = statistics_preferences()
        initial_pace = initial["pace"]
        unit = "wpm" if initial_pace == "cpm" else "cpm"
        click('[data-action="nav-settings"]', "nav.settings")
        click('[data-action="typing-statistics"]', "settings.typing.statistics", button=not web)
        wait_for(lambda: visible("settings.typing.show_statistics"), "separate typing statistics settings")
        click(f'[name="typing-pace"][value="{unit}"]', f"settings.typing.{unit}")
        wait_for(lambda: statistics_preferences()["pace"] == unit, "saved pace selection")
        click("#pref-stats", "settings.typing.show_statistics")
        wait_for(lambda: statistics_preferences()["stats"] != initial["stats"], "saved statistics visibility")
        assert statistics_preferences()["pace"] == unit
        click('[data-action="typing-statistics-back"]', "common.back", button=not web)
        click('[data-action="typing-statistics"]', "settings.typing.statistics", button=not web)
        click("#pref-stats", "settings.typing.show_statistics")
        click(f'[name="typing-pace"][value="{initial_pace}"]', f"settings.typing.{initial_pace}")
        def restored():
            saved = statistics_preferences()
            return saved["pace"] == initial_pace and saved["stats"] == initial["stats"]
        wait_for(restored, "restored typing statistics preferences")
        click('[data-action="typing-statistics-back"]', "common.back", button=not web)

    def mode(mode, key):
        click('[data-action="nav-settings"]', "nav.settings")
        click('[data-action="japanese-input"]', "settings.typing.input_mode")
        wait_for(lambda: visible("settings.typing.japanese_ime"), "Japanese input choice")
        if mode == "japaneseIme":
            capture("japanese-input-wide")
        click(f'dialog.choice-picker [data-choice-option="{mode}"]', key)
        wait_for(lambda: browser.run("return JSON.parse(localStorage.getItem('study-preferences-v1')).japaneseInputMode") == mode,
                 "saved Japanese input method")
    def open_study(resume=False):
        click('[data-action="nav-practice"]', "nav.practice")
        if web:
            browser.click('[data-lesson="soseki-cat-opening"]')
        elif resume:
            flutter_click(browser, catalog["practice.continue_practice"], button=True)
        else:
            flutter_click(browser, CHINESE["cat"], button=True)
        if not resume:
            click('[data-action=start]', "practice.begin", button=not web)
        wait_for(lambda: visible("practice.focus.title"), "active practice")
    addr = {"trackId":"ja-zh-CN","lessonId":"soseki-cat-opening","revision":1}
    def assert_ime():
        assert browser.engine("open", addr)["checkpoint"]["inputProfile"]["mode"] == "japaneseIme"
    def commit(grapheme, compose=False):
        wait_for(lambda: browser.run("""
          return document.activeElement instanceof HTMLInputElement ||
            document.activeElement instanceof HTMLTextAreaElement
        """), "focused IME entry")
        browser.run("""
            const [text, composing] = arguments;
            const field = document.activeElement;
            if (composing) field.dispatchEvent(new CompositionEvent('compositionstart', {bubbles:true, data:''}));
            field.value = text;
            field.dispatchEvent(new InputEvent('input', {
              data: text, inputType: composing ? 'insertCompositionText' : 'insertFromComposition',
              bubbles: true, isComposing: composing,
            }));
        """, grapheme, compose)
    check_statistics_settings()
    mode("japaneseIme", "settings.typing.japanese_ime")
    click('[data-action="nav-settings"]', "nav.settings")
    click('#pref-romaji', 'settings.typing.romaji_hints')
    open_study()
    assert_ime()
    if web:
        commit(chr(0x543e), compose=True)
        assert browser.engine("open", addr)["checkpoint"]["typed"] == ""
        browser.run("document.activeElement.dispatchEvent(new CompositionEvent('compositionend', {bubbles:true,data:'\u543e'}));")
    else:
        commit(chr(0x543e))
    wait_for(lambda: browser.engine("open", addr)["checkpoint"]["typed"] == chr(0x543e), "first committed grapheme")
    mode("direct", "settings.typing.direct_romaji")
    open_study(resume=True)
    assert_ime()
    ime_word = "\u543e\u8f29"
    ime_hint = catalog["practice.typing_hint"].format(input=ime_word)
    wait_for(lambda: browser.run("""
        return document.querySelector('.words [data-word-input]')?.textContent === arguments[0];
    """, ime_hint) if web else label_point(browser, ime_hint), "pinned IME word hint after changing the default mode")
    commit(chr(0x8f29))
    wait_for(lambda: browser.engine("open", addr)["checkpoint"]["unit"] == 1, "pinned IME consumed the second grapheme")
    click('[data-action="nav-settings"]', "nav.settings")
    click('[data-action="analysis-settings"]', "settings.analysis")
    wait_for(lambda: visible("settings.analysis_summary"), "analysis options")
    capture("analysis-settings-wide")
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait analysis settings")
        if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
            focus_x11_window(450, 820)
            wait_for(lambda: browser.run('return document.hasFocus();'), 'focus resized analysis settings')
        capture("analysis-settings-portrait")
    if web:
        browser.click('#pref-study-grammar')
        browser.click('#pref-study-words')
    else:
        flutter_click(browser, catalog['practice.grammar_tab'])
        flutter_click(browser, catalog['practice.word_tab'])
    def options():
        return browser.run("""
            const prefs = JSON.parse(localStorage.getItem('study-preferences-v1'));
            return !prefs.showStudyGrammar && !prefs.showStudyWords;
        """)
    wait_for(options, "persisted analysis visibility")

    resources_entry = '[data-action="settings-resources"]'
    resources_label = catalog["settings.packs_and_models"]
    tab_to(browser, web, resources_entry, resources_label)
    entry_scroll = browser.run("return scrollY;") if web else None
    browser.keys("\ue007")
    wait_for(lambda: visible("storage.title"), "resources from article analysis")
    resources_back = '[data-action="settings-resources-back"]'
    back_label = catalog["common.back"]
    wait_for(lambda: has_keyboard_focus(browser, web, resources_back, back_label),
             "focus contextual Resources Back")
    browser.keys("\ue007")
    wait_for(lambda: visible("settings.analysis_summary"), "return to article analysis")
    wait_for(lambda: has_keyboard_focus(browser, web, resources_entry, resources_label),
             "focus article analysis resource entry")
    if web:
        assert browser.run("return scrollY;") == entry_scroll
    tab_to(browser, web, '[data-action="analysis-settings-back"]', back_label, reverse=True)
    browser.keys("\ue007")
    wait_for(lambda: visible("settings.typing.input_mode"), "return to Japanese settings")

    open_study(resume=True)
    assert_ime()
    assert browser.engine("open", addr)["checkpoint"]["unit"] == 1
    browser.size(1320, 880)
    wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen Korean import")
    if os.environ.get('DISPLAY') and not browser.run('return document.hasFocus();'):
        focus_x11_window(1320, 880)
        wait_for(lambda: browser.run('return document.hasFocus();'), 'focus resized Korean import window')
    click('[data-action="nav-discover"]', "nav.discover")
    click('[data-action="open-import"]', "import.article.import_text")
    click('[data-action="import-text"]', 'import.article.paste_text')
    if web:
        browser.click('#import-title')
    else:
        flutter_click(browser, catalog['import.article.article_title'])
    browser.keys('Dubeolsik Check')
    if web:
        choose_web_language(browser, "#import-language", "ko")
        browser.click('#import-text')
    else:
        flutter_click(browser, catalog['language.learning_language'])
        flutter_click(browser, catalog['language.name.ko'])
        flutter_click(browser, catalog['import.article.original'])
    commit("\N{HANGUL SYLLABLE GGA}\N{HANGUL SYLLABLE CI}.")
    if web:
        browser.click('#article-import button[type=submit]')
    else:
        flutter_click(browser, catalog['import.article.title'], button=True)
    wait_for(lambda: any(lesson['title'] == 'Dubeolsik Check' for lesson in browser.engine('library')['lessons']),
             "Korean import")
    article = next(lesson for lesson in browser.engine('library')['lessons'] if lesson['title'] == 'Dubeolsik Check')
    korean = {"trackId": "ko-zh-CN", "lessonId": article["id"], "revision": article["revision"]}
    click('[data-action="start"]', "practice.begin", button=not web)
    wait_for(lambda: visible("practice.focus.title"), "Korean input")
    capture("korean-study-wide")
    browser.keys("r")
    wait_for(lambda: browser.engine("open", korean)["checkpoint"]["errors"] == 1, "rejected unshifted Dubeolsik key")
    browser.chord("\ue008", "r")
    wait_for(lambda: browser.engine("open", korean)["checkpoint"]["typed"] == "R", "accepted shifted Dubeolsik key")
    if not widescreen_only:
        browser.size(450, 820)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait Korean input")
        capture("korean-study-portrait")
    browser.keys("kcl")
    wait_for(lambda: browser.engine("open", korean)["checkpoint"]["complete"], "completed Korean word")
    print(f"{frontend} input profiles: Japanese composition, pinned resume, analysis visibility and shifted Dubeolsik", flush=True)



def check_typing_rejection(browser, frontend, snapshots, selection, layout):
    def checkpoint():
        return browser.engine("open", selection)["checkpoint"]

    def has_rejected_tint(name=None):
        frame = browser.remote("GET", "/screenshot")
        if name:
            snapshots.mkdir(parents=True, exist_ok=True)
            (snapshots / f"{frontend}-mistyped-word-{name}.png").write_bytes(base64.b64decode(frame))
        return browser.remote("POST", "/execute/async", {"script": """
            const [frame, done] = arguments;
            const image = new Image();
            image.onload = () => {
                const canvas = document.createElement('canvas');
                canvas.width = image.width;
                canvas.height = image.height;
                const context = canvas.getContext('2d');
                context.drawImage(image, 0, 0);
                const pixels = context.getImageData(0, 0, image.width, image.height).data;
                let match = 0;
                for (let i = 0; i < pixels.length; i += 4) {
                    if (pixels[i] === 248 && pixels[i + 1] === 217 && pixels[i + 2] === 221 && ++match > 20) {
                        return done(true);
                    }
                }
                done(false);
            };
            image.onerror = () => done(false);
            image.src = 'data:image/png;base64,' + frame;
        """, "args": [frame]})

    before = checkpoint()
    browser.run("""
        const bridge = window.__TAURI__;
        const invoke = bridge.core.invoke.bind(bridge.core);
        const gate = window.typologueTypingGate = {bridge, held: []};
        window.__TAURI__ = {...bridge, core: {...bridge.core, invoke(command, args) {
            const operation = args?.request?.operation;
            if (operation !== 'savePracticeProgress' && operation !== 'input') return invoke(command, args);
            return new Promise(resolve => gate.held.push(resolve)).then(() => invoke(command, args));
        }}};
    """)
    try:
        browser.keys("x")
        wait_for(lambda: browser.run("return typologueTypingGate.held.length;"), "typing save held before the engine")
        assert has_rejected_tint(layout), "the active word flashes while the save is still held"
        assert_practice_position(before, checkpoint(), 0)
        time.sleep(.32)
        assert not has_rejected_tint(), "the tint clears before the delayed save arrives"
    finally:
        browser.run("""
            const gate = window.typologueTypingGate;
            window.__TAURI__ = gate.bridge;
            gate.held.splice(0).forEach(release => release());
        """)
    saved = wait_for(lambda: state if (state := checkpoint())["errors"] == before["errors"] + 1 else None,
                     "rejection is saved exactly once")
    for key in ("sessionId", "sentence", "unit", "typed", "accepted"):
        assert saved[key] == before[key], (key, before, saved)
    assert not has_rejected_tint(), "the save reply leaves the expired tint clear"
    return saved


def check_reading_layout(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    senior = "\u5148\u8f29"
    title = "\u5148\u8f29\u306e\u8aad\u307f"
    imported = browser.engine("importArticle", {
        "requestId": "reading-layout-fixture",
        "language": "ja",
        "title": title,
        "source": {"kind": "text", "text": senior + "\u3002"},
    })
    cat = {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1}
    selected = {"trackId": "ja-zh-CN", "lessonId": imported["articleId"], "revision": imported["revision"]}

    def click(selector, label, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button)

    def capture(name):
        time.sleep(.25)
        browser.screenshot(snapshots / f"{frontend}-reading-{name}.png")

    def open_lesson(selection, name, resume=False):
        library_title = CATALOG["practice.library_title"]
        if web:
            click('[data-action="nav-practice"]', CHINESE["practice"])
            wait_for(lambda: browser.run("return document.querySelector('h1')?.textContent === arguments[0];",
                                         library_title), "My Practice before opening the reading fixture")
            click(f'[data-lesson="{selection["lessonId"]}"]', name, button=True)
        else:
            def library_visible():
                return browser.run("""
                    return [...document.querySelectorAll('flt-semantics')].some(node =>
                        (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0]);
                """, library_title)

            def click_settled(label, description):
                previous = None

                def settled():
                    nonlocal previous
                    point = label_point(browser, label, button=True)
                    stable = point if point == previous else None
                    previous = point
                    return stable

                browser.pointer(*wait_for(settled, description))

            location = wait_for(lambda: "library" if library_visible() else
                                "study" if label_point(browser, CHINESE["back"], button=True) else None,
                                "My Practice or the Study Back action")
            if location == "study":
                click_settled(CHINESE["back"], "settled Back to My Practice action")
                wait_for(library_visible, "My Practice before opening the reading fixture")
            click_settled(name, "settled lesson action in My Practice")

        def studying():
            if web:
                return browser.run("return !!document.querySelector('.reading-line.current');")
            return label_point(browser, CHINESE["focus"])

        if not resume:
            def overview():
                if web:
                    return browser.run("return !!document.querySelector('.overview-title');")
                return browser.run("""
                    return [...document.querySelectorAll('flt-semantics')].some(node =>
                        (node.getAttribute('aria-label') || node.textContent).trim() === arguments[0]);
                """, CHINESE["overview"])

            def destination():
                if studying():
                    return "study"
                if overview():
                    scroll_overview_to_end(browser, web)
                    if web or label_point(browser, CHINESE["start"], button=True):
                        return "overview"
                return None

            if wait_for(destination, "reading practice or its overview Start action") == "overview":
                click('[data-action="start"]', CHINESE["start"], button=True)
        wait_for(studying, "Japanese study line")

    def fragments(selection, expected):
        data = browser.engine("open", selection)["lesson"]["sentences"][0]["units"][0]["readingFragments"]
        assert [(item["text"], item["kana"], item["romaji"]) for item in data] == expected, data

    def next_n_is_visible():
        return browser.run("""
            const line = document.querySelector('.reading-line.current');
            const group = line.querySelector('.reading-group[data-reading-word="先輩"]');
            const item = group.dataset.wrap === 'split'
                ? group.querySelector('.reading-fragment') : group.querySelector('.reading-whole');
            const key = item.querySelector('.hint-next');
            const rect = key.getBoundingClientRect();
            const region = item.querySelector('.reading-keyline').getBoundingClientRect();
            return key.textContent === 'n' && getComputedStyle(key).textDecorationLine.includes('underline')
                && rect.top >= region.top - 1 && rect.bottom <= region.bottom + 1
                && rect.left >= region.left - 1 && rect.right <= region.right + 1;
        """)

    def cat_hint_shape(prefix, overflow=False):
        return browser.run("""
            const [word, prefix, overflow] = arguments;
            const group = [...document.querySelectorAll('.reading-line.current .reading-group')]
                .find(item => item.dataset.readingWord === word);
            const item = group?.querySelector('.reading-whole.active');
            const hint = item?.querySelector('.hint');
            const row = item?.querySelector('.reading-keyline');
            const next = row?.querySelector('.hint-next');
            if (hint?.textContent !== 'neko' || hint.querySelector('.hint-done').textContent !== prefix
                || next.textContent !== 'neko'[prefix.length]
                || !getComputedStyle(next).textDecorationLine.includes('underline')) return false;
            const key = next.getBoundingClientRect();
            const clip = row.getBoundingClientRect();
            if (key.left < clip.left - 1 || key.right > clip.right + 1) return false;
            if (overflow) {
                const text = item.querySelector('.reading-core-window');
                return group.dataset.wrap === 'scroll' && text.tabIndex === 0 && row.tabIndex === 0
                    && text.scrollWidth > text.clientWidth && row.scrollWidth > row.clientWidth;
            }
            const pill = hint.getBoundingClientRect();
            const base = item.querySelector('.reading-base').getBoundingClientRect();
            return group.dataset.wrap === 'whole' && pill.left >= clip.left - 1 && pill.right <= clip.right + 1
                && row.scrollWidth <= row.clientWidth && Math.abs(pill.left + pill.right - base.left - base.right) < 2;
        """, "\u732b", prefix, overflow)

    def caret_at(word, fragment=None):
        return browser.run("""
            const [word, fragment] = arguments;
            const markers = [...document.querySelectorAll('[data-typing-lines] .passage-caret')]
                .filter(marker => getComputedStyle(marker).visibility === 'visible');
            if (markers.length !== 1) return false;
            const marker = markers[0];
            const base = marker.parentElement;
            const line = marker.getBoundingClientRect();
            const edge = base.getBoundingClientRect();
            return base.closest('[data-reading-word]')?.dataset.readingWord === word
                && (!fragment || base.textContent === fragment)
                && marker.getAttribute('aria-hidden') === 'true'
                && Math.abs(line.right - edge.right) < 1 && line.width === 2 && line.height > 8
                && line.top >= edge.top && line.bottom <= edge.bottom;
        """, word, fragment)

    def force_web_width(word, capture_name=None):
        browser.run("""
            const line = document.querySelector('.reading-line.current');
            const group = [...line.querySelectorAll('.reading-group')].find(item => item.dataset.readingWord === arguments[0]);
            const pieces = [...group.querySelectorAll('.reading-fragment .reading-core')];
            line.style.inlineSize = (Math.ceil(Math.max(...pieces.map(part => part.getBoundingClientRect().width))) + 1) + 'px';
        """, word)
        wait_for(lambda: browser.run("""
            const group = [...document.querySelectorAll('.reading-line.current .reading-group')]
                .find(item => item.dataset.readingWord === arguments[0]);
            if (group?.dataset.wrap !== 'split') return false;
            const parts = [...group.querySelectorAll('.reading-fragment')];
            return parts.length === 2 && parts[0].getBoundingClientRect().bottom < parts[1].getBoundingClientRect().top
                && [...parts].every(part => part.querySelector('button').getAttribute('aria-label') === arguments[0]);
        """, word), "verified word and reading slices split together")
        wait_for(lambda: caret_at(word, "\u8f29"), "one caret at the final visible reading fragment")
        if capture_name:
            wait_for(next_n_is_visible, "underlined second n visible at the forced width")
            capture(capture_name)
        browser.run("document.querySelector('.reading-line.current').style.inlineSize = '';")
        wait_for(lambda: browser.run("""
            return [...document.querySelectorAll('.reading-line.current .reading-group')]
                .some(item => item.dataset.readingWord === arguments[0] && item.dataset.wrap === 'whole');
        """, word), "return to the complete reading word")

    fragments(cat, [("\u543e", "\u308f\u304c", "wa ga"), ("\u8f29", "\u306f\u3044", "ha i")])
    fragments(selected, [("\u5148", "\u305b\u3093", "se n"), ("\u8f29", "\u3071\u3044", "pa i")])
    open_lesson(cat, CHINESE["cat"])
    if web:
        wait_for(lambda: caret_at("\u543e\u8f29"), "caret at the active word")
        force_web_width("\u543e\u8f29")
        browser.run("""
            const animate = Element.prototype.animate;
            window.passageCaretMoves = [];
            Element.prototype.animate = function (frames, options) {
                if (this.matches('.passage-caret')) {
                    window.passageCaretMoves.push([this.dataset.unit, frames[0].transform, options.duration]);
                }
                return animate.call(this, frames, options);
            };
            const matchMedia = window.matchMedia.bind(window);
            window.matchMedia = query => window.reduceCaretMotion && query === '(prefers-reduced-motion: reduce)'
                ? {matches: true} : matchMedia(query);
        """)
        browser.keys("wagahai")
        wait_for(lambda: caret_at("\u306f"), "caret settles at the next word")
        assert browser.run("""
            return window.passageCaretMoves.some(([unit, start, duration]) =>
                unit === '1' && start.startsWith('translateX(-') && duration > 0 && duration < 200);
        """), "advancing on the same row animates the independent caret"
        browser.run("""
            window.passageCaretMoves.length = 0;
            window.reduceCaretMotion = true;
        """)
        browser.keys("han")
        wait_for(lambda: caret_at("\u732b"), "reduced-motion caret appears at the next word")
        assert not browser.run("return window.passageCaretMoves.length;"), "reduced motion skips caret animation"
        browser.run("window.reduceCaretMotion = false;")
    else:
        browser.keys("wagahaihan")
    partial_cat = wait_for(
        lambda: state if (state := browser.engine("open", cat)["checkpoint"])["typed"] == "n" else None,
        "partial neko input",
    )
    if web:
        wait_for(lambda: cat_hint_shape("n"), "all neko keys fit in widescreen")
    capture("neko-wide")
    partial_cat = check_typing_rejection(browser, frontend, snapshots, cat, "wide")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait neko")
        if web:
            wait_for(lambda: cat_hint_shape("n"), "all neko keys fit below the narrow glyph")
            wait_for(lambda: caret_at("\u732b"), "caret follows portrait reflow")
        capture("neko-portrait")
        click('[data-action="focus"]', CHINESE["focus"])
        wait_for(lambda: browser.run("return !!document.querySelector('.shell.focus');") if web
                 else label_point(browser, CHINESE["exit"]), "Focus for the same word")
        if web:
            wait_for(lambda: cat_hint_shape("n"), "full prompt remains visible in Focus")
            wait_for(lambda: caret_at("\u732b"), "Focus keeps the same caret anchor")
        capture("neko-focus-portrait")
        partial_cat = check_typing_rejection(browser, frontend, snapshots, cat, "focus-portrait")
        browser.keys("\ue00c")
        assert_practice_position(partial_cat, browser.engine("open", cat)["checkpoint"], 0)
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "wide reading fixture")

    if web:
        browser.keys("ek")
        wait_for(lambda: cat_hint_shape("nek"), "same run with the last key underlined")

        def forced_cat_hint():
            browser.run("document.querySelector('.reading-line.current').style.inlineSize = '24px';")
            return cat_hint_shape("nek", overflow=True)

        wait_for(forced_cat_hint, "separate reading and key overflow with the final key in view")
        browser.run("document.querySelector('.reading-line.current').style.inlineSize = '';")
        wait_for(lambda: cat_hint_shape("nek"), "full input restored after forced width")
    open_lesson(selected, title)
    browser.keys("sen")
    wait_for(lambda: browser.engine("open", selected)["checkpoint"]["typed"] == "sen", "first n in the pair")
    before = browser.engine("open", selected)["checkpoint"]
    capture("senpai-wide")
    if web:
        wait_for(next_n_is_visible, "underlined second n visible on the whole group")
        force_web_width(senior, "senpai-forced-wide")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "reading portrait viewport")
    click('[data-action="focus"]', CHINESE["focus"])
    if web:
        wait_for(lambda: browser.run("return !!document.querySelector('.shell.focus .reading-group');"), "Focus reading")
        wait_for(next_n_is_visible, "underlined second n visible in Focus")
    else:
        wait_for(lambda: label_point(browser, CHINESE["exit"]), "Focus reading")
    assert browser.engine("open", selected)["checkpoint"]["typed"] == "sen"
    capture("senpai-focus-wide" if widescreen_only else "senpai-focus-portrait")
    browser.keys("\ue00c")
    browser.size(1320, 880)
    wait_for(lambda: browser.run("return innerWidth >= 768"), "reading wide viewport")
    open_lesson(selected, title, resume=True)
    can_pause = browser.engine("library").get("canPausePracticeSessions")
    if can_pause:
        restored = wait_for(
            lambda: state if (state := browser.engine("open", selected))["session"]["status"] == "inProgress" else None,
            "the reading fixture has resumed",
        )
    else:
        restored = browser.engine("open", selected)
    assert_practice_position(before, restored["checkpoint"], 2 if can_pause else 0)
    browser.keys("npai")
    wait_for(lambda: browser.engine("open", selected)["checkpoint"]["complete"], "second n and remaining keys")
    assert browser.engine("open", selected)["checkpoint"]["errors"] == 0
    print(f"{frontend}: verified Japanese reading slices, transient mistype feedback, partial nn, Focus, resize and resume", flush=True)


def check_bundled_work_revisions(browser, frontend, snapshots, widescreen_only, library):
    web = frontend == "web"
    work_id = "miyazawa-the-cat-office"
    latest = current_work(library, work_id)
    latest_revision = latest["revision"]
    assert latest_revision >= 2
    assert any(item["id"] == work_id and item["revision"] == 1 and item.get("historical") for item in library["works"])
    start, end = 127, 128

    def accept(revision):
        return browser.engine("beginWorkPortion", {"trackId": "ja-zh-CN", "workId": work_id,
            "revision": revision, "start": start, "end": end})

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector), label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def enter(selection, state, key):
        return browser.engine("input", {"selection": selection, "sequence": state["checkpoint"]["sequence"], "key": key})

    old = accept(1)
    original = browser.engine("open", old)
    old_line = original["lesson"]["sentences"][0]
    first_keys = old_line["units"][original["checkpoint"]["unit"]]["keys"][0]
    assert len(first_keys) > 2
    saved = enter(old, original, first_keys[0])["checkpoint"]
    assert saved["typed"] == first_keys[0]
    browser.run("""
        const bridge = window.__TAURI__;
        const invoke = bridge.core.invoke.bind(bridge.core);
        window.workRevisionPreviews = [];
        window.workRevisionContexts = [];
        window.releaseWorkRevisionContext = null;
        window.__TAURI__ = {...bridge, core: {...bridge.core, async invoke(command, args) {
            if (args?.request?.operation === 'discoverPreview') workRevisionPreviews.push(args.request.payload);
            if (args?.request?.operation === 'getPassageContext') {
                workRevisionContexts.push(args.request.payload);
                const context = await invoke(command, args);
                await new Promise(resolve => { window.releaseWorkRevisionContext = resolve; });
                return context;
            }
            return invoke(command, args);
        }}};
    """)
    click('[data-action="nav-discover"]', CATALOG["nav.discover"], button=False)
    if web:
        click(f'[data-preview-id="{work_id}"][data-revision="{latest_revision}"]', latest["title"])
        assert browser.run("return document.querySelectorAll(`[data-preview-id='${arguments[0]}']`).length === 1;", work_id)
    else:
        flutter_discover_result(browser, latest["title"], latest["sentenceCount"])
    wait_for(lambda: browser.run("return workRevisionPreviews.some(item => item.articleId === arguments[0] && item.revision === arguments[1]);",
                                 work_id, latest_revision),
             "Discover previews the new work revision")
    click('[data-action="nav-practice"]', CATALOG["nav.practice"], button=False)
    earlier_label = CATALOG["import.article.earlier_revision"].replace("{revision, number}", "1")
    resume = f'[data-action="resume-portion"][data-portion="{old["lessonId"]}"][data-revision="1"]'
    resume_label = CATALOG["portion.resume_range"].format(title=latest["title"], range=portion_range_label(start, end))

    def earlier_visible():
        if web:
            return browser.run("return document.querySelector(arguments[0])?.closest('.lesson-row')?.textContent.includes(arguments[1]);", resume, earlier_label)
        return label_point(browser, earlier_label)

    wait_for(earlier_visible, "previous work revision in My Practice")
    time.sleep(.22)
    browser.screenshot(snapshots / f"{frontend}-bundled-work-revision-wide.png")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(earlier_visible, "previous work revision in portrait")
        time.sleep(.22)
        browser.screenshot(snapshots / f"{frontend}-bundled-work-revision-portrait.png")
    click(resume, resume_label)
    wait_for(lambda: browser.run("return !!document.querySelector('.study-grid')") if web
             else label_point(browser, CHINESE["focus"]), "restored Study for the old revision")
    resumed = browser.engine("open", old)
    assert resumed["planId"] == original["planId"]
    assert resumed["session"]["id"] == original["session"]["id"]
    assert resumed["checkpoint"]["typed"] == saved["typed"]
    browser.keys(first_keys[1])
    wait_for(lambda: browser.engine("open", old)["checkpoint"]["typed"] == first_keys[:2], "typing continues in the old plan")

    old_checkpoint = browser.engine("open", old)["checkpoint"]
    preview = browser.engine("workPreview", {
        "trackId": old["trackId"], "workId": work_id, "revision": 1,
        "start": start, "end": end, "windowStart": start - 1,
    })
    preceding, observed, following = [row["text"] for row in preview["sentences"][:3]]
    locate = '.study-sentence [data-action="review-occurrence"]'
    locate_label = CATALOG["practice.locate_source_sentence"]
    variants = [("wide", (1320, 880))]
    if not widescreen_only:
        variants.append(("portrait", (390, 740)))
    for layout, size in variants:
        browser.size(*size)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", layout == "portrait"),
                 f"{layout} portion source")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*size)
            wait_for(lambda: browser.run("return document.hasFocus();"), "focused study window")
        if layout == "wide":
            click('[data-action="study-sentence"]', CATALOG["practice.current_sentence"])
        elif not web:
            browser.run("""
                document.elementFromPoint(185, 520)?.dispatchEvent(new WheelEvent('wheel', {
                    bubbles: true, clientX: 185, clientY: 520, deltaY: 600,
                }));
            """)
            flutter_click(browser, CATALOG["practice.sentence_tab"], button=True)
        tab_to(browser, web, locate, locate_label, reverse=not web and layout == "wide", max_steps=96)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', observed),
                 "highlighted portion sentence receives keyboard focus")
        check_original_sentence_layout(browser, web)
        wait_for(lambda: browser.run("return typeof window.releaseWorkRevisionContext === 'function';"),
                 "pinned context is ready to arrive")
        browser.run("""
            const release = window.releaseWorkRevisionContext;
            window.releaseWorkRevisionContext = null;
            release();
        """)
        if web:
            wait_for(lambda: browser.run("""
                const selected = document.querySelector('.review-active-sentence');
                return selected?.previousElementSibling?.textContent === arguments[0] &&
                    selected.nextElementSibling?.textContent === arguments[1];
            """, preceding, following), "the source shows both neighbors outside the portion")
        else:
            wait_for(lambda: label_point(browser, preceding) and label_point(browser, following),
                     "the source shows both neighbors outside the portion")
        assert has_keyboard_focus(browser, web, '[data-study-focus="source-sentence"]', observed)
        check_original_sentence_layout(browser, web)
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-bundled-portion-source-{layout}.png")
        tab_to(browser, web, '[data-action="review-occurrence-back"]', CATALOG["common.back"], reverse=True)
        browser.keys("\ue007")
        wait_for(lambda: has_keyboard_focus(browser, web, locate, locate_label), "return to the current sentence panel")
        assert browser.engine("open", old)["checkpoint"] == old_checkpoint
    assert browser.run("return workRevisionContexts;") == [
        {"selection": old, "sentence": 0, "units": [0, len(old_line["units"])]} for _ in variants
    ]

    new = accept(latest_revision)
    state = browser.engine("open", new)
    assert state["planId"] != original["planId"] and state["checkpoint"]["sequence"] == 0
    revised = state["lesson"]["sentences"][0]
    assert revised["text"] == old_line["text"]
    assert any(unit["text"] == "\u5c04" and unit["reading"] == "\u3055" for unit in revised["units"])
    assert any("\u8fbc" in unit["text"] and not unit["keys"] for unit in old_line["units"])
    corrected = next(index for index, unit in enumerate(revised["units"]) if "\u8fbc" in unit["text"] and unit["keys"])
    for unit in revised["units"][:corrected + 1]:
        if unit["keys"]:
            for key in unit["keys"][0]:
                state = enter(new, state, key)
    assert state["checkpoint"]["unit"] > corrected and state["checkpoint"]["errors"] == 0
    if library["packRevision"] >= 28:
        check_reviewed_work_reading(browser, frontend, snapshots, variants, library, click)
    print(f"{frontend}: earlier revision resumes with pinned source context and current revision accepts its restored kana", flush=True)


def check_reviewed_work_reading(browser, frontend, snapshots, variants, library, click):
    web = frontend == "web"
    work = current_work(library, "soseki-i-am-a-cat")
    start, end = 25, 26
    selection = browser.engine("beginWorkPortion", {"trackId": "ja-zh-CN", "workId": work["id"],
        "revision": work["revision"], "start": start, "end": end})
    state = browser.engine("beginPractice", {"selection": selection, "sessionId": "reviewed-reading", "inputProfile": {}})
    source = state["lesson"]["sentences"][0]
    index = next(index for index, unit in enumerate(source["units"]) if unit["text"] == "\u4e0a")
    assert source["units"][index]["reading"] == "\u3046\u3048"
    assert source["units"][index]["keys"] == ["ue"]
    assert source["units"][index + 1]["text"] == "\u4eca"
    assert source["units"][index + 1]["reading"] == "\u3044\u307e"
    for key in "".join(unit["keys"][0] for unit in source["units"][:index] if unit["keys"]):
        state = browser.engine("input", {"selection": selection, "sequence": state["checkpoint"]["sequence"], "key": key})
        assert not state["rejected"]
    assert state["checkpoint"]["unit"] == index
    assert state["checkpoint"]["typed"] == ""

    browser.size(*variants[0][1])
    wait_for(lambda: browser.run("return innerWidth >= 768;"), "wide reviewed reading")
    click('[data-action="nav-practice"]', CATALOG["nav.practice"], button=False)
    resume = f'[data-action="resume-portion"][data-portion="{selection["lessonId"]}"][data-revision="{selection["revision"]}"]'
    resume_label = CATALOG["portion.resume_range"].format(title=work["title"], range=portion_range_label(start, end))
    click(resume, resume_label)
    target = '.study-grid .reading-group[data-reading-word="\u4e0a"]'

    def annotated():
        if web:
            return browser.run("""
                const panel = document.querySelector(arguments[0]);
                return [...panel?.querySelectorAll('.active .reading-kana') ?? []].some(node =>
                    node.textContent === arguments[1] && node.getClientRects().length > 0);
            """, target, "\u3046\u3048")
        return label_point(browser, "\u3046\u3048")

    wait_for(annotated, "reviewed kana is visible at the active unit")
    browser.keys("u")
    partial = wait_for(lambda: saved if (saved := browser.engine("open", selection)["checkpoint"])["typed"] == "u" else None,
                       "first key of the reviewed reading")
    assert partial["unit"] == index and partial["errors"] == 0
    for layout, size in variants:
        browser.size(*size)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", size[0]), f"{layout} reviewed reading")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*size)
        wait_for(annotated, "reviewed kana remains visible after resize")
        time.sleep(.2)
        browser.screenshot(snapshots / f"{frontend}-reviewed-work-reading-{layout}.png")
    browser.keys("e")
    wait_for(lambda: browser.engine("open", selection)["checkpoint"]["unit"] == index + 1, "advance to the authored ruby")
    assert browser.engine("open", selection)["checkpoint"]["errors"] == 0


def check_katakana_compounds(browser, binary, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    title = "\u30d1\u30fc\u30c6\u30a3\u30fc\u306e\u6e96\u5099"
    source = (
        "\u30d5\u30a1\u30a4\u30eb\u3092\u30b9\u30bf\u30c3\u30d5\u306b"
        "\u308f\u305f\u3057\u3066\u3001\u30d1\u30fc\u30c6\u30a3\u30fc\u306e"
        "\u3058\u3085\u3093\u3073\u3092\u3066\u3064\u3060\u3063\u305f\u3002"
    )
    imported = browser.engine("importArticle", {
        "requestId": "katakana-compounds",
        "title": title,
        "language": "ja",
        "source": {"kind": "text", "text": source},
    })
    selection = imported["selection"]
    address = {"articleId": imported["articleId"], "revision": imported["revision"]}

    def stored_units():
        article = browser.engine("loadArticle", address)
        assert article["body"] == source, article["body"]
        units = article["lesson"]["sentences"][0]["units"]
        assert "".join(unit["text"] for unit in units) == source, units
        return units

    def click(selector, label):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=True)

    def study(resume=False):
        click('[data-action="nav-practice"]', CHINESE["practice"])
        click(f'[data-lesson="{selection["lessonId"]}"]', title)
        if not resume:
            click('[data-action="start"]', CHINESE["start"])
        wait_for(lambda: browser.run("return !!document.querySelector('.reading-line.current');") if web
                 else label_point(browser, CHINESE["focus"]), "study the imported sentence")

    def saved(session_id):
        return browser.engine("resumePractice", {"sessionId": session_id})

    def hint_appears(hint):
        if not web:
            return label_point(browser, hint)
        return browser.run("""
            const hint = document.querySelector('.reading-line.current .hint');
            return hint?.textContent === arguments[0] &&
                hint.querySelector('.hint-done')?.textContent === 'f' &&
                hint.querySelector('.hint-next')?.textContent === 'a' &&
                hint.getBoundingClientRect().bottom <= innerHeight;
        """, hint)

    units = stored_units()
    study()
    active = browser.engine("open", selection)
    keys = (active.get("inputKeys") or [[unit["keys"] for unit in units]])[0]
    key_stream = "".join(variants[0] for variants in keys if variants)
    assert key_stream.startswith("fairu") and "sutaffu" in key_stream and "pa-ti-" in key_stream, key_stream
    first_hint = keys[0][0]
    session_id = active["session"]["id"]
    browser.keys("f")
    partial = wait_for(
        lambda: checkpoint if (checkpoint := saved(session_id)["checkpoint"])["typed"] == "f" else None,
        "partial compound input",
    )
    assert (partial["sentence"], partial["unit"], partial["errors"]) == (0, 0, 0), partial
    layouts = [(1320, 880, "wide")]
    if not widescreen_only:
        layouts.append((390, 740, "portrait"))
    for width, height, layout in layouts:
        browser.size(width, height)
        wait_for(lambda: browser.run("return (innerWidth < 768) === arguments[0];", width < 768), layout)
        wait_for(lambda: hint_appears(first_hint), "compound hint remains visible")
        browser.screenshot(snapshots / f"{frontend}-katakana-compounds-{layout}.png")

    click('[data-action="nav-practice"]', CHINESE["practice"])
    paused = wait_for(
        lambda: result if (result := saved(session_id))["session"]["status"] == "paused" else None,
        "paused compound input",
    )
    assert_practice_position(partial, paused["checkpoint"], 1)
    browser.close()
    browser.launch(binary)
    wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "relaunched app bridge")
    browser.size(width, height)
    assert stored_units() == units
    reopened = saved(session_id)
    assert reopened["checkpoint"] == paused["checkpoint"]
    assert reopened["planId"] == active["planId"]
    assert reopened["session"]["parseId"] == active["session"]["parseId"]
    study(resume=True)
    wait_for(lambda: hint_appears(first_hint), "compound hint after relaunch")
    browser.keys(key_stream[1:])
    complete = wait_for(
        lambda: checkpoint if (checkpoint := saved(session_id)["checkpoint"])["complete"] else None,
        "complete the imported sentence",
    )
    assert complete["errors"] == 0 and complete["accepted"] == len(key_stream), complete
    wait_for(lambda: browser.run("return !!document.querySelector('.completion-metrics');") if web
             else label_point(browser, CATALOG["review.title"]), "completed input opens review")
    print(f"{frontend}: imported katakana compound hints, exact relaunch, and review after error-free input",
          flush=True)


def check_authored_ruby(browser, binary, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    # https://www.aozora.gr.jp/cards/000148/files/789_14547.html (I Am a Cat, opening chapter)
    # Unannotated, the bundled parser reads these words as kyou and rinka.
    prefix = "\u3053\u306e\u57a3\u6839\u306e\u7a74\u306f"
    today = "\u4eca\u65e5"
    today_reading = "\u3053\u3093\u306b\u3061"
    middle = "\u306b\u81f3\u308b\u307e\u3067\u543e\u8f29\u304c"
    neighbor = "\u96a3\u5bb6"
    neighbor_reading = "\u3068\u306a\u308a"
    suffix = "\u306e\u4e09\u6bdb\u3092\u8a2a\u554f\u3059\u308b\u6642\u306e\u901a\u8def\u306b\u306a\u3063\u3066\u3044\u308b\u3002"
    title = CHINESE["cat"] + "\uff08\u629c\u7c8b\uff09"
    filename, chapter = "I Am a Cat.epub", "EPUB/opening.xhtml"

    def ruby(word, reading):
        return f"<ruby>{word}<rp>\uff08</rp><rt>{reading}</rt><rp>\uff09</rp></ruby>"

    xhtml = (
        '<html xmlns="http://www.w3.org/1999/xhtml"><body><p>'
        + prefix + ruby(today, today_reading) + middle + ruby(neighbor, neighbor_reading) + suffix
        + "</p></body></html>"
    )
    imported = browser.engine("importArticle", {
        "requestId": "authored-ruby-fixture",
        "language": "ja",
        "title": title,
        "source": {"kind": "epub", "name": filename, "chapter": chapter, "xhtml": xhtml},
    })
    address = {"articleId": imported["articleId"], "revision": imported["revision"]}
    selection = {"trackId": "ja-zh-CN", "lessonId": imported["articleId"], "revision": imported["revision"]}
    expected_body = prefix + today + middle + neighbor + suffix
    today_start = len(prefix.encode("utf-8"))
    neighbor_start = len((prefix + today + middle).encode("utf-8"))
    expected_ruby = [
        {"span": [today_start, today_start + len(today.encode("utf-8"))], "reading": today_reading},
        {"span": [neighbor_start, neighbor_start + len(neighbor.encode("utf-8"))], "reading": neighbor_reading},
    ]

    def article_fixture():
        article = browser.engine("loadArticle", address)
        assert article["body"] == expected_body, article["body"]
        assert article["origin"] == {"kind": "file", "filename": filename, "chapter": chapter}, article["origin"]
        assert article["sourceRuby"] == expected_ruby, article.get("sourceRuby")
        return article["lesson"]["sentences"][0]["units"]

    def state():
        return browser.engine("open", selection)

    def click(selector, label, button=False):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0]);", selector), selector)
            browser.click(selector)
        else:
            flutter_click(browser, label, button)

    def open_lesson(resume=False):
        click('[data-action="nav-practice"]', CHINESE["practice"])
        if not web:
            wait_for(lambda: label_point(browser, CATALOG["practice.library_title"]), "My Practice")
        click(f'[data-lesson="{selection["lessonId"]}"]', title, button=True)
        if not resume:
            click('[data-action="start"]', CHINESE["start"], button=True)
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector('.reading-line.current');"), "Japanese study line")
        else:
            wait_for(lambda: label_point(browser, CHINESE["focus"]), "Japanese study line")

    def readings_visible():
        if not web:
            return label_point(browser, today_reading) and label_point(browser, neighbor_reading)
        return browser.run("""
            const groups = [...document.querySelectorAll('.reading-line.current .reading-group')];
            return [[arguments[0], arguments[1]], [arguments[2], arguments[3]]].every(([word, reading]) => {
                const group = groups.find(node => node.dataset.readingWord === word);
                const kana = group?.querySelector('.reading-whole .reading-kana');
                return kana?.textContent === reading && kana.getClientRects().length > 0;
            }) && groups.find(node => node.dataset.readingWord === arguments[0])
                ?.querySelector('.hint-done')?.textContent === 'kon';
        """, today, today_reading, neighbor, neighbor_reading)

    article_units = article_fixture()
    open_lesson()
    active = state()
    units = active["lesson"]["sentences"][0]["units"]
    today_index, today_unit = next((index, unit) for index, unit in enumerate(units) if unit["text"] == today)
    neighbor_unit = next(unit for unit in units if unit["text"] == neighbor)
    assert (today_unit["reading"], today_unit["romaji"], today_unit["keys"]) == (
        today_reading, "konnichi", ["konnnichi", "konnniti"]
    ), today_unit
    assert (neighbor_unit["reading"], neighbor_unit["romaji"], neighbor_unit["keys"]) == (
        neighbor_reading, "tonari", ["tonari"]
    ), neighbor_unit
    alternate_readings = browser.engine("library")["packRevision"] >= 24
    if alternate_readings:
        for track, source in (("ja-zh-CN", "tomoshi"), ("ja-en", "jmdict")):
            target = {**selection, "trackId": track}
            senses = browser.engine("lookup", {"selection": target, "sentence": 0, "unit": today_index})
            matches = [sense for sense in senses if sense["source"] == source and sense["entry"].startswith("1579110:")]
            assert {sense["entry"] for sense in matches} == {"1579110:1", "1579110:2"}, senses
            assert len(matches) == 2
            for sense in matches:
                assert sense["reading"] == today_reading, sense
                exams = [row for row in sense["levelAssignments"] if row["source"] == "openjlpt"]
                assert [row["levelId"] for row in exams] == ["n3"], exams
            if track == selection["trackId"]:
                today_gloss = matches[0]["gloss"]
    browser.keys("".join(unit["keys"][0] for unit in units[:today_index] if unit["keys"]) + "kon")
    partial = wait_for(
        lambda: checkpoint if (checkpoint := state()["checkpoint"])["unit"] == today_index
        and checkpoint["typed"] == "kon" else None,
        "partial authored reading",
    )
    assert partial["errors"] == 0, partial
    wait_for(readings_visible, "both authored readings in the study line")
    browser.screenshot(snapshots / f"{frontend}-authored-ruby-wide.png")
    if not widescreen_only:
        browser.size(390, 740)
        wait_for(lambda: browser.run("return innerWidth < 768"), "portrait study")
        wait_for(readings_visible, "both authored readings after wrapping")
        browser.screenshot(snapshots / f"{frontend}-authored-ruby-portrait.png")
        browser.size(1320, 880)
        wait_for(lambda: browser.run("return innerWidth >= 768"), "widescreen study")

    click('[data-action="nav-practice"]', CHINESE["practice"])
    parked = wait_for(
        lambda: practice if (practice := state())["session"]["status"] == "paused" else None,
        "saved authored-reading checkpoint",
    )
    assert_practice_position(partial, parked["checkpoint"], 1)
    browser.close()
    browser.launch(binary)
    wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "restarted app bridge")
    browser.size(1320, 880)
    assert article_fixture() == article_units
    reopened = state()
    assert reopened["checkpoint"] == parked["checkpoint"]
    assert reopened["planId"] == active["planId"]
    assert reopened["session"]["parseId"] == active["session"]["parseId"]
    assert reopened["lesson"]["sentences"][0]["units"] == units
    open_lesson(resume=True)
    wait_for(readings_visible, "authored reading restored on screen")
    assert_practice_position(parked["checkpoint"], state()["checkpoint"], 1)

    click('[data-action="nav-settings"]', CATALOG['nav.settings'])
    for selector, label, field in (
        ('#pref-kana', 'settings.typing.kana_readings', 'showFurigana'),
        ('#pref-romaji', 'settings.typing.romaji_hints', 'showRomajiOnKana'),
    ):
        click(selector, CATALOG[label])
        wait_for(lambda: browser.engine('getStudyPreferences', {'language': 'ja'})
                 ['profile']['display'][field] is False, f'{field} saved')
        if web:
            wait_for(lambda: browser.run('return !!document.querySelector(arguments[0]);',
                                         selector + ':not(:checked)'), f'{field} updated on screen')
    open_lesson(resume=True)
    current = state()
    for key in ('sentence', 'unit', 'typed', 'accepted', 'errors'):
        assert current['checkpoint'][key] == partial[key], (key, current['checkpoint'], partial)
    assert current['planId'] == active['planId']

    def hint_shown(panel, accepted):
        hint = CATALOG['practice.typing_hint'].format(input=accepted)
        if not web:
            return label_point(browser, today_reading) and label_point(browser, hint)
        return browser.run("""
            const panel = document.querySelector(arguments[0]);
            const reading = panel?.querySelector('.panel-header .reading');
            const hint = panel?.querySelector('[data-word-input]');
            const bounds = hint?.getBoundingClientRect();
            return reading?.textContent === arguments[1] && hint?.textContent === arguments[2]
                && bounds?.height > 0 && bounds.top >= 0 && bounds.bottom <= innerHeight
                && [...document.querySelectorAll('.reading-line.current .reading-kana, .reading-line.current .reading-romaji')]
                    .every(annotation => !annotation.textContent.trim());
        """, panel, today_reading, hint)

    def scroll_portrait(amount):
        browser.run("""
            document.elementFromPoint(18, 660)?.dispatchEvent(new WheelEvent('wheel', {
                bubbles: true, clientX: 18, clientY: 660, deltaY: arguments[0],
            }));
        """, amount)

    def portrait_word_card(show):
        if web:
            browser.run("""
                if (arguments[0]) document.querySelector('.words').scrollIntoView({block: 'center'});
                else window.scrollTo(0, 0);
            """, show)
        else:
            scroll_portrait(440 if show else -1200)

    layouts = [("wide", (1320, 880))]
    if not widescreen_only:
        layouts.append(("portrait", (430, 920)))
    for layout, dimensions in layouts:
        browser.size(*dimensions)
        if layout == 'portrait':
            wait_for(lambda: browser.run('return innerWidth < 768'), 'portrait word tabs')
            if not web and not label_point(browser, CATALOG['practice.word_tab']):
                scroll_portrait(260)
            click('[data-action="tab-word"]', CATALOG['practice.word_tab'])
            portrait_word_card(True)
        wait_for(lambda: hint_shown('.words', 'konnnichi'), "authored reading and direct input in Standard Study")
        browser.screenshot(snapshots / f"{frontend}-word-input-study-{layout}.png")
        if alternate_readings:
            wait_for(lambda: browser.run("""
                const senses = document.querySelectorAll('.words [data-source="tomoshi"][data-entry^="1579110:"]');
                return senses.length === 2 && senses[0].textContent.includes(arguments[0]);
            """, today_gloss) if web else label_point(browser, today_gloss),
                     "the Japanese word panel uses a sense for the authored reading")
            browser.screenshot(snapshots / f"{frontend}-japanese-reading-senses-{layout}.png")
        if layout == 'portrait':
            portrait_word_card(False)
        if web:
            click('[data-action="focus"]', CHINESE['focus'])
        else:
            previous = None

            def settled_focus():
                nonlocal previous
                position = label_point(browser, CHINESE['focus'], button=True)
                settled = position if position == previous and position and position[1] < 90 else None
                previous = position
                return settled

            browser.pointer(*wait_for(settled_focus, 'Focus entry at the settled top of Study'))
        click('[data-action="peek"]', CHINESE['lookup'])
        wait_for(lambda: hint_shown('.peek', 'konnnichi'), "authored reading and direct input in Focus lookup")
        browser.screenshot(snapshots / f"{frontend}-word-input-focus-{layout}.png")
        click('.peek [data-action="close-peek"]', CATALOG['practice.focus.close_lookup'])
        wait_for(lambda: not hint_shown('.peek', 'konnnichi'), "Focus lookup closes before exiting")
        browser.keys('\ue00c')
        wait_for(lambda: browser.run("return !!document.querySelector('.study-grid');") if web
                 else label_point(browser, CHINESE['settings']), "Standard Study after Focus lookup")
        assert_practice_position(current['checkpoint'], state()['checkpoint'], 0)

    if not widescreen_only:
        portrait_word_card(True)
    browser.keys('nnit')
    wait_for(lambda: state()['checkpoint']['typed'] == 'konnnit', "partial alternative spelling")
    wait_for(lambda: hint_shown('.words', 'konnniti'), "hint follows accepted alternative prefix")
    browser.keys('i')
    next_unit = next(index for index in range(today_index + 1, len(units)) if units[index]["keys"])
    advanced = wait_for(
        lambda: checkpoint if (checkpoint := state()["checkpoint"])["unit"] == next_unit else None,
        "completed authored reading after relaunch",
    )
    assert advanced["typed"] == "" and advanced["errors"] == 0, advanced
    print(f"{frontend}: EPUB source ruby, original typing keys and restored partial checkpoint", flush=True)
    if alternate_readings:
        print(f"{frontend}: authored reading resolves the same Japanese senses and JLPT level in both references", flush=True)


def check_readonly_readings(browser, frontend, snapshots, widescreen_only):
    web = frontend == "web"
    fixture = APP.parent / "resources/language-packs/definitions/ja/corpus/soseki-i-am-a-cat.txt"
    beginning = "\u3053\u306e\u57a3\u6839\u306e\u7a74\u306f"
    annotated = beginning + fixture.read_text(encoding="utf-8").split(beginning, 1)[1].split("\u3002", 1)[0] + "\u3002"
    today = "\u4eca\u65e5"
    readings = [
        (today, "\u3053\u3093\u306b\u3061", "konnichi"),
        ("\u96a3\u5bb6", "\u3068\u306a\u308a", "tonari"),
    ]
    original, html = annotated, annotated
    for surface, kana, _ in readings:
        ruby = f"{surface}\u300a{kana}\u300b"
        assert ruby in annotated, annotated
        original = original.replace(ruby, surface)
        html = html.replace(ruby, f"<ruby>{surface}<rt>{kana}</rt></ruby>")
    title = CHINESE["cat"] + "\uff08\u629c\u7c8b\uff09"
    imported = browser.engine("importArticle", {
        "requestId": "readonly-reading-fixture", "language": "ja", "title": title,
        "source": {"kind": "epub", "name": "I Am a Cat.epub", "chapter": "opening.xhtml",
                   "xhtml": f'<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{html}</p></body></html>'},
    })
    selection = imported["selection"]
    lesson_button = f'[data-action="lesson"][data-lesson="{selection["lessonId"]}"]'
    skipped_label = CATALOG["review.sentence_skipped"]

    def click(selector, label, button=True):
        if web:
            wait_for(lambda: browser.run("return !!document.querySelector(arguments[0])?.getClientRects().length;", selector),
                     label)
            browser.click(selector)
        else:
            flutter_click(browser, label, button=button)

    def checkpoint():
        return browser.engine("previewArticleOverview", selection)["checkpoint"]

    def open_library_item():
        click('[data-action="nav-practice"]', CHINESE["practice"], button=False)
        if not web:
            wait_for(lambda: label_point(browser, CATALOG["practice.library_title"]), "My Practice")
        click(lesson_button, title)

    variants = [("wide", (1320, 880))]
    if not widescreen_only:
        variants.append(("portrait", (430, 920)))

    def resize(size):
        browser.size(*size)
        wait_for(lambda: browser.run("return innerWidth === arguments[0];", size[0]), "reading viewport")
        if os.environ.get("DISPLAY") and not browser.run("return document.hasFocus();"):
            focus_x11_window(*size)

    def visible(review=False, annotated=True):
        if not web:
            heading = CATALOG["review.title"] if review else CHINESE["overview"]
            return (label_point(browser, heading) and label_point(browser, original)
                    and (not review or label_point(browser, skipped_label)))
        selector = ".review-reading" if review else ".overview-passage"
        return browser.run(PASSAGE_SOURCE_TEXT + r"""
            const [selector, original, readings, review, annotated, skipped] = arguments;
            const passage = document.querySelector(selector);
            const line = passage?.querySelector('p');
            const body = review ? line?.querySelector(':scope > span[lang]') : line;
            if (sourceText(body) !== original || body.querySelector('.reading-keyline, .hint')) return false;
            const visible = node => getComputedStyle(node).visibility === 'visible' && node.getClientRects().length > 0;
            const groups = [...body.querySelectorAll('.reading-group')];
            if (!annotated && groups.length) return false;
            if (annotated && !readings.every(([surface, kana, romaji]) => {
                const group = groups.find(node => node.dataset.readingWord === surface);
                const annotation = kind => [...group?.querySelectorAll(kind) ?? []].filter(visible)
                    .map(node => node.textContent.trim()).join('').replace(/\s+/g, '');
                return annotation('.reading-kana') === kana && annotation('.reading-romaji') === romaji;
            })) return false;
            const marks = [...body.querySelectorAll('mark.review-skipped-unit')].filter(visible);
            return marks.length === Number(review) && (!review ||
                (marks[0].textContent === readings[0][0] &&
                 passage.querySelector('.sentence-coverage')?.textContent === skipped));
        """, selector, original, readings, review, annotated, skipped_label)

    def capture(view, review=False):
        for layout, size in variants:
            resize(size)
            if review:
                browser.run("""
                    if (arguments[0]) return window.scrollTo(0, 0);
                    const x = innerWidth / 2, y = innerHeight / 2;
                    document.elementFromPoint(x, y)?.dispatchEvent(new WheelEvent('wheel', {
                        bubbles: true, clientX: x, clientY: y, deltaY: -10_000,
                    }));
                """, web)
            browser.pointer(size[0] - 12, 80)
            wait_for(lambda: visible(review=review), f"{layout} {view} source and readings")
            time.sleep(.3)
            browser.screenshot(snapshots / f"{frontend}-readonly-readings-{view}-{layout}.png")
        resize(variants[0][1])

    initial = checkpoint()
    sessions = browser.engine("listPracticeSessions", {})
    open_library_item()
    capture("overview")
    assert checkpoint() == initial and browser.engine("listPracticeSessions", {}) == sessions

    click('[data-action="start"]', CHINESE["start"])
    wait_for(lambda: browser.run("return !!document.querySelector('.reading-line.current');")
             if web else label_point(browser, CHINESE["focus"]), "active Study")
    units = browser.engine("open", selection)["lesson"]["sentences"][0]["units"]
    target = next(index for index, unit in enumerate(units) if unit["text"] == today)
    browser.keys("".join(unit["keys"][0] for unit in units[:target] if unit["keys"]) + "kon")
    partial = wait_for(lambda: saved if (saved := checkpoint())["unit"] == target and saved["typed"] == "kon" else None,
                       "partially typed authored reading")
    assert partial["errors"] == 0, partial
    click('[data-action="overview"]', CHINESE["overview_link"], button=False)
    wait_for(visible, "the Study overview keeps the authored reading")
    assert_practice_position(partial, checkpoint(), 0)
    click('[data-action="overview-back"]', CATALOG["common.back"])
    wait_for(lambda: browser.run("return !!document.querySelector('.reading-line.current');")
             if web else label_point(browser, CHINESE["focus"]), "return to the original Study cursor")
    assert_practice_position(partial, checkpoint(), 0)

    browser.chord("\ue00a", "n")
    skipped = wait_for(lambda: saved if (saved := checkpoint()).get("skipped") == [[0, target]] else None,
                       "skip the exact authored word")
    browser.keys("".join(unit["keys"][0] for unit in units[skipped["unit"]:] if unit["keys"]))
    completed = wait_for(lambda: saved if (saved := checkpoint())["complete"] else None, "finish the original sentence")
    assert completed["errors"] == 0 and completed["skipped"] == [[0, target]], completed
    capture("review", review=True)

    click('[data-action="nav-settings"]', CATALOG["nav.settings"], button=False)
    for selector, key, preference in (
        ("#pref-kana", "settings.typing.kana_readings", "showFurigana"),
        ("#pref-romaji", "settings.typing.romaji_hints", "showRomajiOnKana"),
    ):
        click(selector, CATALOG[key], button=False)
        wait_for(lambda: browser.engine("getStudyPreferences", {"language": "ja"})["profile"]["display"][preference] is False,
                 f"{preference} disabled")
    open_library_item()
    wait_for(lambda: visible(review=True, annotated=False), "read the original skipped word with readings hidden")
    assert checkpoint() == completed
    print(f"{frontend}: pinned readings in Overview and Review, unchanged typing state and exact skipped source span", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frontend", choices=["web", "flutter"])
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--native-driver", type=Path)
    parser.add_argument("--widescreen-only", action="store_true")
    parser.add_argument("--minimum-study-viewport", action="store_true",
                        help="Run the study grammar scroll check at the minimum desktop width")
    parser.add_argument("--snapshot-dir", type=Path, default=APP / "artifacts/snapshots")
    parser.add_argument("--inference-directory", type=Path, help="Install this inference directory into the test profile")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--services", action="store_true", help="Check inference and corpus operations using runtime overrides")
    mode.add_argument("--live-overview", action="store_true", help="Generate short-lesson overviews with the installed local model")
    mode.add_argument("--summary-translation-retry", action="store_true", help="Retry one summary translation and preserve the validated overview")
    mode.add_argument("--long-works", action="store_true", help="Practice and resume portions of both full Aozora works")
    mode.add_argument("--bundled-work-revisions", action="store_true", help="Check corrected work readings and exact continuation of an earlier bundled revision")
    mode.add_argument("--shortcuts", action="store_true", help="Exercise shortcut capture and study commands with hardware key events")
    mode.add_argument("--focus-mode", action="store_true", help="Check the Focus sheet, sentence retry, lookup, word audio, and Standard Study restoration")
    mode.add_argument("--study-panels", action="store_true", help="Check Standard Study panels and current-sentence source navigation")
    mode.add_argument("--kanji-reference", action="store_true", help="Check sourced Japanese character evidence in Standard Study")
    mode.add_argument("--study-grammar-scroll", action="store_true", help="Check grammar scrolling through background analysis and source navigation")
    mode.add_argument("--discover-summary", action="store_true", help="Check Discover preview speech and cancellation without opening Study")
    mode.add_argument("--offline-article-copies", action="store_true", help="Manage and re-download offline article copies from Discover")
    mode.add_argument("--structured-article", action="store_true", help="Check headline and byline from public HTML after an offline relaunch")
    mode.add_argument("--overview-entry", action="store_true", help="Check read-only article overview, return position and exact practice activation")
    mode.add_argument("--course-next-lesson", action="store_true", help="Check next-lesson preview and resume with a pack containing the VOA sequence")
    mode.add_argument("--dialogue-turns", action="store_true", help="Verify published speakers through Study, Focus, original sentence and review")
    mode.add_argument("--dark-mode", action="store_true", help="Check appearance settings, persistence and dark study layouts")
    mode.add_argument("--portion-handles", action="store_true", help="Drag both boundaries and verify keyboard steps and edge scrolling")
    mode.add_argument("--portion-scroll", action="store_true", help="Check continuous source scrolling and anchored rolling windows")
    mode.add_argument("--portion-coverage", action="store_true", help="Check skipped units in review and typed versus covered portion progress")
    mode.add_argument("--portion-revisit", action="store_true", help="Revisit a skipped sentence after completing a work and verify clean coverage")
    mode.add_argument("--boundary", action="store_true", help="Check late local boundary recommendations and Restore")
    mode.add_argument("--bilingual", action="store_true", help="Check bilingual portions using deterministic local translations")
    mode.add_argument("--portion-setup", action="store_true", help="Check reference and translation resource routes from a portion")
    mode.add_argument("--portion-activation", action="store_true", help="Activate an imported translation model and reopen the bilingual draft")
    mode.add_argument("--cache-actions", action="store_true", help="Exercise scoped cache cleanup and rebuild using a local test provider")
    mode.add_argument("--word-context", action="store_true", help="Check occurrence-specific contextual word notes in Study and Word Detail")
    mode.add_argument("--contextual-sense", action="store_true", help="Open and save a non-first contextual dictionary sense from Study")
    mode.add_argument("--review-context", action="store_true", help="Prepare exact sentence analysis from grammar Review and Word Detail")
    mode.add_argument("--review-tabs", action="store_true", help="Check pinned review tabs, independent reading positions, and source previews")
    mode.add_argument("--unresolved-review", action="store_true", help="Check review of forms without dictionary senses")
    mode.add_argument("--passage-analysis", action="store_true", help="Continue background analysis when an accepted portion is open")
    mode.add_argument("--resource-releases", action="store_true", help="Import a language pack through the native picker, relaunch and uninstall")
    mode.add_argument("--recommended-pack", type=Path, help="Verify the recommended Korean starter archive")
    mode.add_argument("--resource-details", action="store_true", help="Inspect the local model, shared translation and pack recording")
    mode.add_argument("--storage-refresh-recovery", action="store_true", help="Retry an interrupted storage inventory refresh")
    mode.add_argument('--planning', action='store_true', help='Check daily planning, imports, storage and feed settings')
    mode.add_argument('--backup', action='store_true', help='Exercise portable backup and separate mistake export')
    mode.add_argument("--personal", action="store_true", help="Review saved words, notes and their original sentences")
    mode.add_argument("--favorite-word-filters", action="store_true", help="Filter favorite words by their saved part of speech")
    mode.add_argument("--studied-elements", action="store_true", help="Browse studied elements and an observed cross-article link")
    mode.add_argument("--element-filters", action="store_true", help="Filter words and fixed expressions by group, scope, and level")
    mode.add_argument("--word-group-options", action="store_true", help="Check available Language Elements word groups in the bundled pack")
    mode.add_argument("--word-metadata", action="store_true", help="Show exact word forms and input keys for current, archived, and saved words")
    mode.add_argument("--speaker-context", action="store_true", help="Check contextual speaker names, touch targets, and keyboard tooltips")
    mode.add_argument("--related-expressions", action="store_true", help="Follow curated grammar relations and their exact original source")
    mode.add_argument("--published-related-expressions", action="store_true", help="Check published fixed expressions and related Japanese and Korean constructions")
    mode.add_argument("--extended-lexical", action="store_true", help="Follow published Japanese and Korean dictionary links from Word Detail")
    mode.add_argument("--mistakes", action="store_true", help="Redo a committed mistake and inspect its exact source")
    mode.add_argument("--epub", action="store_true", help="Import a selected UTF-8 EPUB chapter")
    mode.add_argument("--article-import-navigation", action="store_true", help="Check article import drafts and keyboard return")
    mode.add_argument("--authored-ruby", action="store_true", help="Check authored Japanese EPUB readings and resume typing after relaunch")
    mode.add_argument("--katakana-compounds", action="store_true", help="Type imported katakana compounds and resume partial input after relaunch")
    mode.add_argument("--readonly-readings", action="store_true", help="Check pinned Japanese readings and skipped words in Overview and Review")
    mode.add_argument("--article-revisions", action="store_true", help="Edit a source and resume its earlier revision")
    mode.add_argument("--input-profile", action="store_true", help="Check Japanese composition and Korean hardware input")
    mode.add_argument("--korean-pilot", action="store_true", help="Complete the bundled Korean beginner dialogue")
    mode.add_argument("--krdict", action="store_true", help="Check offline Korean definitions and reference switching with pack revision 6")
    mode.add_argument("--english-dictionary", action="store_true", help="Check ECDICT word groups and inflection citations with pack revision 20")
    mode.add_argument("--wordnet", action="store_true", help="Follow cited WordNet definitions and exact relations with pack revision 25")
    mode.add_argument("--reading-layout", action="store_true", help="Check Japanese reading groups and partial nn resume")
    args = parser.parse_args()
    if args.minimum_study_viewport and (not args.study_grammar_scroll or args.widescreen_only):
        parser.error("--minimum-study-viewport requires --study-grammar-scroll in portrait")
    binary = (args.binary or APP / f"artifacts/{args.frontend}/debug/typologue").resolve()
    driver = shutil.which("tauri-driver")
    if not driver:
        parser.error("tauri-driver must be on PATH")
    with tempfile.TemporaryDirectory(prefix="typologue-ui-") as temp:
        temp = Path(temp)
        model_trace = None
        env = {
            **os.environ, "TYPOLOGUE_DATA_DIR": str(temp / "study"),
            "XDG_DATA_HOME": str(temp / "data"), "XDG_CONFIG_HOME": str(temp / "config"),
            "XDG_CACHE_HOME": str(temp / "cache"), "LIBGL_ALWAYS_SOFTWARE": "1",
        }
        if args.offline_article_copies:
            env["PATH"] = offline_copy_curl(temp / "offline-https")
        elif args.structured_article:
            env["PATH"] = structured_article_curl(temp / "structured-https")
        if args.resource_releases or args.recommended_pack:
            import io
            import tarfile

            pack = Path(os.environ.get("TYPOLOGUE_PACK_DIR") or (binary.parent / "pack"))
            manifest = json.loads((pack / "manifest.json").read_text(encoding="utf-8"))
            manifest["revision"] += 1
            release_copy = temp / "study" / "installed-packs" / f"{manifest['id']}@{manifest['revision']}"
            archive_path = temp / "release.typopack"
            manifest_data = json.dumps(manifest).encode("utf-8")
            with tarfile.open(archive_path, "w", format=tarfile.USTAR_FORMAT) as archive:
                header = tarfile.TarInfo("manifest.json")
                header.size = len(manifest_data)
                archive.addfile(header, io.BytesIO(manifest_data))
                for entry in manifest["files"]:
                    name = entry["path"]
                    archive.add(pack / name, arcname=name, recursive=False)
            env.pop("TYPOLOGUE_PACK_DIR", None)
        if args.reading_layout:
            pack = temp / "reading-pack"
            source_pack = Path(os.environ.get("TYPOLOGUE_PACK_DIR") or (binary.parent / "pack"))
            shutil.copytree(source_pack, pack)
            dictionary = pack / "dictionary.sqlite3"
            with sqlite3.connect(dictionary) as db:
                db.execute("INSERT INTO senses VALUES (?,?,?,?,?,?,?,?,?)",
                           ("ja", "zh-CN", "\u5148\u8f29", "\u5148\u8f29", "\u305b\u3093\u3071\u3044",
                            "\u524d\u8f88", "editorial", "reading-layout-fixture", 0))
            manifest_path = pack / "manifest.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            metadata = next(item for item in manifest["files"] if item["path"] == dictionary.name)
            contents = dictionary.read_bytes()
            metadata.update(bytes=len(contents), sha256=hashlib.sha256(contents).hexdigest())
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            env["TYPOLOGUE_PACK_DIR"] = str(pack)
        if args.inference_directory:
            companion = args.inference_directory.resolve()
            if not companion.is_dir():
                parser.error("--inference-directory must point to a companion directory")
            (temp / "study").mkdir()
            (temp / "study/inference").symlink_to(companion, target_is_directory=True)
            env.pop("TYPOLOGUE_LLAMA_COMPLETION", None)
            env.pop("TYPOLOGUE_MODEL", None)
        elif args.resource_details:
            inference = temp / "study" / "inference"
            inference.mkdir(parents=True)
            runner = inference / "llama-completion"
            runner.write_text("#!/bin/sh\nexit 0\n", encoding="ascii")
            runner.chmod(0o700)
            (inference / "model.gguf").write_bytes(b"local model fixture")
            env.pop("TYPOLOGUE_LLAMA_COMPLETION", None)
            env.pop("TYPOLOGUE_MODEL", None)
        elif args.portion_activation:
            fixture = temp / "portion-activation"
            env["TYPOLOGUE_TRANSLATION_RUNNER"] = str(portion_activation_fixture(fixture))
            for variable in ("TYPOLOGUE_TRANSLATION_DIR", "TYPOLOGUE_TRANSLATION_SCRIPT",
                             "TYPOLOGUE_LLAMA_COMPLETION", "TYPOLOGUE_MODEL"):
                env.pop(variable, None)
        elif args.long_works:
            runner = temp / "record-inference"
            runner.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "from pathlib import Path\n"
                "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_bytes()\n"
                "body = prompt.decode().partition('<|im_start|>user\\n')[2].partition('<|im_end|>')[0]\n"
                "payload = json.loads(body)\n"
                "if isinstance(payload, (list, dict)):\n"
                "    with Path(sys.argv[0]).with_suffix('.jsonl').open('a', encoding='utf-8') as log:\n"
                "        log.write(json.dumps(payload) + '\\n')\n",
                encoding="ascii",
            )
            runner.chmod(0o700)
            model = temp / "model-placeholder.gguf"
            model.touch()
            model_trace = runner.with_suffix(".jsonl")
            env.update(TYPOLOGUE_LLAMA_COMPLETION=str(runner), TYPOLOGUE_MODEL=str(model))
        elif args.boundary:
            runner = temp / "boundary-inference"
            runner.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys, time\n"
                "from pathlib import Path\n"
                "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text()\n"
                "guide = json.loads(prompt.split('<|im_start|>user\\n', 1)[1].split('<|im_end|>', 1)[0])\n"
                "candidate = next(stop['id'] for stop in guide['candidates'] if stop['id'] != guide['deterministic'])\n"
                "time.sleep(2.4)\n"
                "print(json.dumps({'candidate': candidate}))\n",
                encoding="ascii",
            )
            runner.chmod(0o700)
            model = temp / "model-placeholder.gguf"
            model.touch()
            env.update(TYPOLOGUE_LLAMA_COMPLETION=str(runner), TYPOLOGUE_MODEL=str(model))
        elif args.related_expressions:
            runner = temp / "grammar-suggestions"
            suggestion_trace = runner.with_suffix(".jsonl")
            runner.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "from pathlib import Path\n"
                "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text()\n"
                "data = json.loads(prompt.split('<|im_start|>user\\n', 1)[1].split('<|im_end|>', 1)[0])\n"
                "if isinstance(data, dict) and 'selected' in data and 'candidates' in data:\n"
                "    with Path(sys.argv[0]).with_suffix('.jsonl').open('a', encoding='utf-8') as log:\n"
                "        log.write(json.dumps(data) + '\\n')\n"
                "    print(json.dumps({'choices': [{'candidate': 1, 'kind': 'usage'}]}))\n",
                encoding="ascii",
            )
            runner.chmod(0o700)
            model = temp / "model-placeholder.gguf"
            model.touch()
            env.update(TYPOLOGUE_LLAMA_COMPLETION=str(runner), TYPOLOGUE_MODEL=str(model))
        elif args.passage_analysis or args.study_grammar_scroll:
            fixture = temp / "passage-analysis"
            env.update(passage_analysis_fixture(fixture))
        elif args.summary_translation_retry:
            fixture = temp / "summary-translation-retry"
            env.update(summary_translation_retry_fixture(fixture))
        elif args.review_context or args.word_context or args.contextual_sense:
            fixture = temp / "review-context"
            fixture.mkdir()
            runner = fixture / "analysis"
            runner.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys, time\n"
                "from pathlib import Path\n"
                "root = Path(sys.argv[0]).parent\n"
                "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text()\n"
                "data = json.loads(prompt.split('<|im_start|>user\\n', 1)[1].split('<|im_end|>', 1)[0])\n"
                "if isinstance(data, list):\n"
                "    print(json.dumps({'text': data[0]['text'], 'evidence': [1]})); sys.exit(0)\n"
                "if isinstance(data, str):\n"
                "    result = ('\\u53eb\\u6211\\u4ee5\\u5b9e\\u739b\\u5229\\u5427\\u3002' if data == 'Call me Ishmael.' else\n"
                "              'I am a cat.' if 'using English words only' in prompt else '\\u6211\\u662f\\u4e00\\u53ea\\u732b\\u3002')\n"
                "    print(json.dumps({'text': result})); sys.exit(0)\n"
                "sentence = data['sentence']\n"
                "trace = root / 'requests.jsonl'\n"
                "previous = trace.exists() and sentence in [json.loads(line) for line in trace.read_text().splitlines()]\n"
                "with trace.open('a', encoding='utf-8') as log: log.write(json.dumps(sentence) + '\\n')\n"
                "if sentence.startswith('\\u540d\\u524d'):\n"
                "    if not previous: print('{invalid fixture response}'); sys.exit(0)\n"
                "    match = next(item for item in data['candidates'] if item['kind'] == 'grammar')\n"
                "    card = {'id': match['id'], 'span': match['span'], 'note': '\\u8fd9\\u91cc\\u7528\\u4e3b\\u9898\\u52a9\\u8bcd\\u5f15\\u51fa\\u53d9\\u8ff0\\u5bf9\\u8c61\\u3002'}\n"
                "    release = 'release-grammar'\n"
                "else:\n"
                "    word = json.loads((root / 'word.json').read_text())\n"
                "    identity = word.get('identity', word)\n"
                "    match = next((item for item in data['candidates'] if item['identity'] == identity), None)\n"
                "    if not match and 'note' in word: print('{\"cards\":[]}'); sys.exit(0)\n"
                "    assert match, (identity, [item['identity'] for item in data['candidates']])\n"
                "    card = {'id': match['id'], 'span': match['span']}\n"
                "    if 'note' in word: card['note'] = word['note']\n"
                "    release = 'release-word'\n"
                "deadline = time.monotonic() + 25\n"
                "while not (root / release).exists() and time.monotonic() < deadline: time.sleep(0.05)\n"
                "print(json.dumps({'cards': [card]}, ensure_ascii=False))\n",
                encoding="ascii",
            )
            runner.chmod(0o700)
            model = fixture / "model-placeholder.gguf"
            model.touch()
            env.update(TYPOLOGUE_LLAMA_COMPLETION=str(runner), TYPOLOGUE_MODEL=str(model))
        elif args.cache_actions or args.bilingual:
            runner = temp / "cache-inference"
            continue_rebuild = temp / "continue-cache-rebuild"
            curriculum_path = APP.parent / "resources/language-packs/definitions/shared/curriculum/starter.json"
            curriculum = json.loads(curriculum_path.read_text(encoding="utf-8"))
            opening = next(lesson for lesson in curriculum["lessons"] if lesson["id"] == "soseki-cat-opening")
            fixture_lines = ""
            if args.bilingual:
                translations = {row["text"]: row["translations"] for row in opening["sentences"]}
                fixture_lines = (
                    f"translations = {ascii(translations)}\n"
                    "sentence = json.loads(prompt.split('<|im_start|>user\\n', 1)[1].split('<|im_end|>', 1)[0])\n"
                    "reference = 'en' if 'using English words only' in prompt else 'zh-CN'\n"
                    "if sentence not in translations: sys.exit(1)\n"
                    "print(json.dumps({'text': translations[sentence][reference]}, ensure_ascii=False))\n"
                    "sys.exit(0)\n"
                )
            runner.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys, time\n"
                "from pathlib import Path\n"
                "prompt = Path(sys.argv[sys.argv.index('--file') + 1]).read_text()\n"
                + fixture_lines +
                "if '\"candidates\"' in prompt:\n"
                "    data = json.loads(prompt.split('<|im_start|>user\\n', 1)[1].split('<|im_end|>', 1)[0])\n"
                f"    if data['sentence'] == {ascii(opening['sentences'][1]['text'])}:\n"
                "        deadline = time.monotonic() + 20\n"
                f"        while not Path({ascii(str(continue_rebuild))}).exists() and time.monotonic() < deadline:\n"
                "            time.sleep(0.05)\n"
                "    result = {'cards': []}\n"
                "elif 'evidence' in prompt:\n"
                "    result = {'text': '\\u732b\\u3067\\u3059\\u3002', 'evidence': [1, 2]}\n"
                "elif 'using English words only' in prompt:\n"
                "    result = {'text': 'It is a cat.'}\n"
                "else:\n"
                "    result = {'text': '\\u662f\\u732b\\u3002'}\n"
                "print(json.dumps(result, ensure_ascii=False))\n",
                encoding="ascii",
            )
            runner.chmod(0o700)
            model = temp / "model-placeholder.gguf"
            model.touch()
            env.update(TYPOLOGUE_LLAMA_COMPLETION=str(runner), TYPOLOGUE_MODEL=str(model))
        port, native_port = available_port(), available_port()
        log = temp / "driver.log"
        with log.open("w") as output:
            driver_args = [driver, "--port", str(port), "--native-port", str(native_port)]
            if args.native_driver:
                driver_args.extend(["--native-driver", str(args.native_driver.resolve())])
            server = subprocess.Popen(
                driver_args,
                env=env, stdout=output, stderr=subprocess.STDOUT, start_new_session=True,
            )
            browser = Browser(port)
            try:
                wait_for(lambda: browser.request("GET", "/status"), "driver")
                browser.launch(binary)
                wait_for(lambda: browser.run("return !!window.__TAURI__?.core;"), "Tauri bridge")
                library = browser.engine("library")
                assert library["build"]["frontend"] == args.frontend, library["build"]
                assert browser.asset("/typologue-frontend.json") == {"frontend": args.frontend}
                assert browser.run("return !!document.querySelector('script[src*=flutter_bootstrap]');") == (args.frontend == "flutter")
                width, height = 1320, 880
                browser.size(width, height)
                if args.services:
                    check_services(browser, library)
                elif args.live_overview:
                    assert library["canAnalyze"], "install an inference companion or configure the provider"
                    check_live_overview(browser, args.frontend, args.snapshot_dir)
                elif args.summary_translation_retry:
                    assert library["canAnalyze"]
                    check_summary_translation_retry(browser, args.frontend, args.snapshot_dir, args.widescreen_only, fixture)
                elif args.long_works:
                    assert library["canAnalyze"], "long-work smoke requires a local runner or the test probe"
                    check_long_works(browser, args.frontend, args.snapshot_dir, library,
                                     temp / "study/study.sqlite3", args.widescreen_only,
                                     model_trace)
                elif args.bundled_work_revisions:
                    check_bundled_work_revisions(browser, args.frontend, args.snapshot_dir, args.widescreen_only, library)
                elif args.shortcuts:
                    check_shortcuts(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.focus_mode:
                    check_focus_mode(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.study_panels:
                    check_study_panels(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.kanji_reference:
                    check_kanji_reference(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.study_grammar_scroll:
                    check_study_grammar_scroll(browser, args.frontend, args.snapshot_dir, args.widescreen_only, fixture,
                                               args.minimum_study_viewport)
                elif args.discover_summary:
                    check_discover_summary(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.offline_article_copies:
                    check_offline_article_copies(browser, args.frontend, args.snapshot_dir, args.widescreen_only, temp)
                elif args.structured_article:
                    check_structured_article(browser, args.frontend, args.snapshot_dir, args.widescreen_only, temp, binary)
                elif args.overview_entry:
                    check_overview_entry(browser, args.frontend, args.snapshot_dir, args.widescreen_only, native=True)
                elif args.course_next_lesson:
                    check_course_next_lesson(browser, args.frontend, args.snapshot_dir, args.widescreen_only, library)
                elif args.dialogue_turns:
                    check_dialogue_turns(browser, args.frontend, args.snapshot_dir, args.widescreen_only, library)
                elif args.dark_mode:
                    check_dark_mode(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_handles:
                    check_portion_handles(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_scroll:
                    check_portion_scrolling(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_coverage:
                    check_portion_coverage(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_revisit:
                    check_portion_revisit(browser, args.frontend, args.snapshot_dir,
                                          temp / "study/study.sqlite3", args.widescreen_only)
                elif args.boundary:
                    assert library["canAnalyze"]
                    check_boundary_recommendation(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.bilingual:
                    assert library["canAnalyze"]
                    check_bilingual(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_setup:
                    check_portion_setup(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.portion_activation:
                    check_portion_activation(browser, binary, args.frontend, args.snapshot_dir, args.widescreen_only, fixture)
                elif args.cache_actions:
                    check_cache_actions(browser, args.frontend, args.snapshot_dir, args.widescreen_only, continue_rebuild)
                elif args.word_context or args.contextual_sense:
                    assert library["canAnalyze"]
                    check_word_context(browser, args.frontend, args.snapshot_dir, args.widescreen_only, fixture,
                                       alternate=args.contextual_sense)
                elif args.review_context:
                    assert library["canAnalyze"]
                    check_review_context(browser, args.frontend, args.snapshot_dir, args.widescreen_only, fixture)
                elif args.review_tabs:
                    check_review_tabs(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.unresolved_review:
                    check_unresolved_review(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.passage_analysis:
                    check_passage_analysis(browser, args.frontend, args.snapshot_dir, args.widescreen_only, fixture)
                elif args.recommended_pack:
                    check_recommended_pack(browser, args.frontend, args.snapshot_dir,
                                           args.recommended_pack.resolve(), archive_path, args.widescreen_only)
                elif args.resource_releases:
                    check_resource_releases(browser, binary, args.frontend, args.snapshot_dir,
                                            archive_path, release_copy, args.widescreen_only)
                elif args.resource_details:
                    check_resource_details(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.storage_refresh_recovery:
                    check_storage_refresh_recovery(browser, args.frontend)
                elif args.planning:
                    check_planning_and_import(browser, args.frontend, args.snapshot_dir, library, args.widescreen_only)
                elif args.backup:
                    check_backup(browser, args.frontend, args.snapshot_dir, args.widescreen_only, temp)
                elif args.epub:
                    check_epub_import(browser, args.frontend, args.snapshot_dir, args.widescreen_only, temp)
                elif args.article_import_navigation:
                    check_article_import_navigation(browser, args.frontend, args.snapshot_dir, args.widescreen_only, temp)
                elif args.authored_ruby:
                    check_authored_ruby(browser, binary, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.katakana_compounds:
                    check_katakana_compounds(browser, binary, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.readonly_readings:
                    check_readonly_readings(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.article_revisions:
                    check_article_revisions(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.input_profile:
                    check_input_profiles(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.korean_pilot:
                    check_korean_pilot(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.krdict:
                    check_krdict(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.english_dictionary:
                    check_english_dictionary(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.wordnet:
                    check_wordnet(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.reading_layout:
                    check_reading_layout(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.personal:
                    check_personal(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.favorite_word_filters:
                    check_favorite_word_filters(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.studied_elements:
                    check_studied_elements(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.element_filters:
                    check_element_filters(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.word_group_options:
                    check_word_group_options(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.word_metadata:
                    check_word_metadata(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.speaker_context:
                    check_speaker_context(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.related_expressions:
                    check_related_expressions(browser, args.frontend, args.snapshot_dir, args.widescreen_only, suggestion_trace)
                elif args.published_related_expressions:
                    check_published_related_expressions(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.extended_lexical:
                    check_extended_lexical_relations(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                elif args.mistakes:
                    check_mistake_drill(browser, args.frontend, args.snapshot_dir, args.widescreen_only)
                else:
                    run_study(browser, args.frontend, args.snapshot_dir, library, args.widescreen_only)
            except Exception:
                if browser.session:
                    try:
                        browser.screenshot(args.snapshot_dir / f"{args.frontend}-failure.png")
                        if args.frontend == "flutter":
                            print(browser.run("return [...document.querySelectorAll('flt-semantics')].map(el => [el.getAttribute('role'), el.getAttribute('aria-label')]).slice(0,60);"))
                    except (RuntimeError, OSError) as capture_error:
                        print(f"Failure screenshot unavailable: {capture_error}")
                print(log.read_text())
                raise
            finally:
                try:
                    browser.close()
                finally:
                    try:
                        os.killpg(server.pid, signal.SIGTERM)
                    except ProcessLookupError:
                        pass
                    server.wait(timeout=10)
                    time.sleep(.35)


if __name__ == "__main__":
    main()
