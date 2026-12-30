package io.github.basilelt.overseer

import android.content.res.Configuration
import android.os.Bundle
import android.view.View
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature

class MainActivity : TauriActivity() {
  private var webView: WebView? = null
  private var night: Int = Configuration.UI_MODE_NIGHT_UNDEFINED
  private var imeOpen = false
  @Volatile private var safe = "{\"open\":false,\"top\":0,\"right\":0,\"bottom\":0,\"left\":0}"

  inner class Insets {
    @JavascriptInterface
    fun get(): String = safe
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    night = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
    window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
    fitKeyboard(findViewById(android.R.id.content))
  }

  // Edge-to-edge windows are neither resized nor panned by the keyboard, so the page stays
  // full height behind it and the composer is hidden: shrink the content by the keyboard inset.
  private fun fitKeyboard(content: View) {
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val open = insets.isVisible(WindowInsetsCompat.Type.ime())
      val bottom = if (open) insets.getInsets(WindowInsetsCompat.Type.ime()).bottom else 0
      if (view.paddingBottom != bottom) view.setPadding(0, 0, 0, bottom)
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val d = resources.displayMetrics.density
      val next = "{\"open\":$open,\"top\":${bars.top / d},\"right\":${bars.right / d},\"bottom\":${if (open) 0f else bars.bottom / d},\"left\":${bars.left / d}}"
      if (next != safe) {
        safe = next
        webView?.evaluateJavascript("window.dispatchEvent(new CustomEvent('overseer:insets',{detail:$next}))", null)
      }
      if (open != imeOpen) {
        imeOpen = open
        webView?.evaluateJavascript("window.dispatchEvent(new CustomEvent('overseer:keyboard',{detail:{open:$open}}))", null)
      }
      insets
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
    webView.addJavascriptInterface(Insets(), "OverseerInsets")
    if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
      WebSettingsCompat.setAlgorithmicDarkeningAllowed(webView.settings, false)
    }
  }

  // The activity handles uiMode itself (no recreate, so the SSH session survives), which leaves
  // the WebView's prefers-color-scheme stale; tell the page directly.
  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    val now = newConfig.uiMode and Configuration.UI_MODE_NIGHT_MASK
    if (now == night) return
    night = now
    val dark = now == Configuration.UI_MODE_NIGHT_YES
    webView?.evaluateJavascript("window.dispatchEvent(new CustomEvent('overseer:system-theme',{detail:{dark:$dark}}))", null)
  }
}
