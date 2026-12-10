(() => {
  let desired = false;
  let applied;
  let updating = false;

  async function update() {
    updating = true;
    try {
      while (applied !== desired) {
        const enabled = desired;
        try {
          await window.__TAURI__.core.invoke("set_study_keyboard_capture", {enabled});
          applied = enabled;
        } catch (error) {
          console.error("Could not set Study keyboard capture", error);
          applied = undefined;
          if (desired === enabled) break;
        }
      }
    } finally {
      updating = false;
    }
  }

  window.typologueSetStudyKeyboardCapture = (enabled) => {
    desired = enabled;
    if (!updating && applied !== desired) void update();
  };
})();

(() => {
  let armed = false;
  let activity;
  let composition;
  let suppressed;
  const printableCode = /^(?:Key[A-Z]|Digit[0-9]|Numpad(?:[0-9]|Add|Subtract|Multiply|Divide|Decimal|Equal|Comma)|Space|Minus|Equal|Bracket(?:Left|Right)|Backslash|Semicolon|Quote|Backquote|Comma|Period|Slash|Intl(?:Backslash|Ro|Yen))$/;

  function activeEditor() {
    let editor = document.activeElement;
    while (editor?.shadowRoot?.activeElement) editor = editor.shadowRoot.activeElement;
    return editor;
  }

  function current(attempt) {
    return armed && activity === attempt && activeEditor() === attempt.editor;
  }

  function restoreKeyboard() {
    activity = undefined;
    if (!suppressed) return;
    const {editor, mode, observer} = suppressed;
    suppressed = undefined;
    observer.disconnect();
    if (editor.getAttribute("inputmode") !== "none") return;
    if (mode === null) editor.removeAttribute("inputmode");
    else editor.setAttribute("inputmode", mode);
  }

  function suppressKeyboard(attempt) {
    if (!current(attempt) || !attempt.physical || composition?.editor === attempt.editor) return;
    const editor = attempt.editor;
    const mode = editor.getAttribute("inputmode");
    if (mode === "none") return;
    if (!suppressed) {
      // Flutter can reset inputmode when it refreshes the focused semantics node.
      const observer = new MutationObserver(() => suppressKeyboard(attempt));
      observer.observe(editor, {attributes: true, attributeFilter: ["inputmode"]});
      suppressed = {editor, mode, observer};
    }
    editor.setAttribute("inputmode", "none");
  }

  async function detectPhysicalKeyboard(attempt) {
    attempt.checking = true;
    try {
      attempt.physical = await window.__TAURI__.core.invoke("has_study_hardware_keyboard") === true;
      suppressKeyboard(attempt);
    } catch (error) {
      console.error("Could not check the iOS Study keyboard", error);
    } finally {
      attempt.checking = false;
    }
  }

  window.typologueSetIosStudyKeyboardCapture = (enabled) => {
    armed = enabled;
    if (!enabled) restoreKeyboard();
  };
  window.typologueAllowIosStudyKeyboard = restoreKeyboard;

  function reopensFocusedFlutterEditor(event) {
    return suppressed && suppressed.editor === activeEditor() &&
      event.composedPath().some((node) => node.matches?.('[flt-semantics-identifier="study-typing-action"]'));
  }

  window.addEventListener("pointerdown", (event) => {
    if (reopensFocusedFlutterEditor(event)) event.preventDefault();
  }, true);

  window.addEventListener("click", (event) => {
    if (!reopensFocusedFlutterEditor(event)) return;
    // Reopen in place before Flutter can move focus to the Start typing button.
    restoreKeyboard();
    event.stopImmediatePropagation();
  }, true);

  // Register before Flutter can consume the key at window capture.
  window.addEventListener("keydown", (event) => {
    if (!armed || !event.isTrusted || event.ctrlKey || event.altKey || event.metaKey || !printableCode.test(event.code)) return;
    const editor = event.composedPath()[0];
    if (editor !== activeEditor() || editor === suppressed?.editor || editor.readOnly ||
        !editor.matches?.("input:not([type=hidden]), textarea, [contenteditable=true]")) return;
    if (event.key.length !== 1 && !event.isComposing && composition?.editor !== editor) return;
    if (event.isComposing && composition?.editor !== editor) composition = {editor};
    if (activity?.editor !== editor) activity = {editor, physical: false, checking: false};
    if (!activity.checking && !activity.physical) void detectPhysicalKeyboard(activity);
  }, true);

  document.addEventListener("compositionstart", (event) => {
    composition = {editor: event.composedPath()[0]};
  }, true);

  document.addEventListener("compositionend", (event) => {
    const finished = composition;
    if (finished?.editor !== event.composedPath()[0]) return;
    // Let WebKit and the frontend finish handling the committed text first.
    window.setTimeout(() => {
      if (composition !== finished) return;
      composition = undefined;
      if (activity) suppressKeyboard(activity);
    }, 0);
  }, true);

  document.addEventListener("focusout", (event) => {
    const editor = event.composedPath()[0];
    if (composition?.editor === editor) composition = undefined;
    if (activity?.editor === editor || suppressed?.editor === editor) restoreKeyboard();
  }, true);
})();
