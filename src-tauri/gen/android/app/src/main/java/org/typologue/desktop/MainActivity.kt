package org.typologue.desktop

import android.os.Bundle
import android.R
import android.content.ComponentCallbacks2
import android.view.InputDevice
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsets
import android.webkit.WebView
import android.widget.FrameLayout
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  private external fun nativeInferenceLifecycle(event: Int)
  internal var studyKeyboardCapture = false

  override fun setContentView(view: View?) {
    if (view !is WebView) {
      super.setContentView(view)
      return
    }
    val content = object : FrameLayout(this) {
      override fun dispatchKeyEventPreIme(event: KeyEvent): Boolean {
        dismissStudyIme(event, view)
        return super.dispatchKeyEventPreIme(event)
      }
    }
    content.addView(view, FrameLayout.LayoutParams(
      FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT,
    ))
    super.setContentView(content)
  }

  private fun dismissStudyIme(event: KeyEvent, webView: WebView) {
    if (!studyKeyboardCapture || !webView.hasFocus() || event.action != KeyEvent.ACTION_DOWN ||
        event.isCtrlPressed || event.isAltPressed || event.isMetaPressed) return
    val device = event.device ?: return
    if (device.isVirtual || !device.supportsSource(InputDevice.SOURCE_KEYBOARD) ||
        device.keyboardType != InputDevice.KEYBOARD_TYPE_ALPHABETIC) return
    val character = event.unicodeChar
    if (!Character.isValidCodePoint(character) || Character.isISOControl(character)) return
    val ime = WindowInsets.Type.ime()
    if (webView.rootWindowInsets?.isVisible(ime) == true) {
      webView.windowInsetsController?.hide(ime)
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    val content = findViewById<android.view.View>(R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, keyboard.bottom))
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.requestApplyInsets(content)
  }

  override fun onStart() {
    super.onStart()
    nativeInferenceLifecycle(0)
  }

  override fun onStop() {
    nativeInferenceLifecycle(1)
    super.onStop()
  }

  @Suppress("DEPRECATION")
  override fun onTrimMemory(level: Int) {
    super.onTrimMemory(level)
    if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW &&
        level != ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
      nativeInferenceLifecycle(2)
    }
  }
}
