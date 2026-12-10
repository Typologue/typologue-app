async function startFlutterOnAndroid(messages) {
  try {
    // Compile an empty module under the same policy as the bundled renderer.
    await WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
  } catch (failure) {
    console.warn('Android WebView cannot compile WebAssembly:', failure);
    const locale = localStorage.getItem('locale') === 'en' ? 'en' : 'zh-CN';
    const [title, instructions] = messages[locale];
    document.documentElement.lang = locale;
    const notice = document.createElement('main');
    notice.className = 'android-startup-notice';
    notice.setAttribute('role', 'alert');
    const heading = document.createElement('h1');
    heading.textContent = title;
    const detail = document.createElement('p');
    detail.textContent = instructions;
    notice.append(heading, detail);
    document.body.append(notice);
    return;
  }

  const bootstrap = document.createElement('script');
  bootstrap.src = 'flutter_engine_bootstrap.js';
  document.body.append(bootstrap);
}
