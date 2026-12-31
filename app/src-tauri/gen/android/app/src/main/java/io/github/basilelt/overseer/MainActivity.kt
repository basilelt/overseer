package io.github.basilelt.overseer

import android.content.res.Configuration
import android.os.Bundle
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.view.View
import java.util.Locale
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
  @Volatile private var safe = "{\"open\":false,\"top\":0,\"right\":0,\"bottom\":0,\"left\":0}"

  inner class Insets {
    @JavascriptInterface
    fun get(): String = safe
  }

  inner class Speech {
    private var engine: TextToSpeech? = null
    private var ready = false
    private var queued: (() -> Unit)? = null
    private var queuedId: String? = null
    private var failed = false

    private fun ensure() {
      if (engine != null) return
      engine = TextToSpeech(applicationContext) { status ->
        ready = status == TextToSpeech.SUCCESS
        if (ready) {
          queued?.invoke()
        } else {
          failed = true
          queuedId?.let { end(it) }
          engine?.shutdown()
          engine = null
        }
        queued = null
        queuedId = null
      }.also {
        it.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
          override fun onStart(id: String?) = event("start", id)
          override fun onDone(id: String?) = end(id)
          @Deprecated("Deprecated in Java")
          override fun onError(id: String?) = end(id)
          override fun onStop(id: String?, interrupted: Boolean) {
            if (!interrupted) end(id)
          }
        })
      }
    }

    private fun event(kind: String, id: String?) {
      val n = id?.toIntOrNull() ?: return
      webView?.post { webView?.evaluateJavascript("window.dispatchEvent(new CustomEvent('overseer:tts-$kind',{detail:{id:$n}}))", null) }
    }

    private fun end(id: String?) = event("end", id)

    @JavascriptInterface
    fun speak(id: Int, text: String, lang: String, rate: Float) {
      runOnUiThread {
        if (failed) {
          end(id.toString())
          return@runOnUiThread
        }
        ensure()
        val run: () -> Unit = {
          engine?.let {
            if (lang.isNotEmpty()) it.setLanguage(Locale.forLanguageTag(lang))
            it.setSpeechRate(rate)
            if (it.speak(text, TextToSpeech.QUEUE_FLUSH, null, id.toString()) != TextToSpeech.SUCCESS) end(id.toString())
          }
        }
        if (ready) {
          run()
        } else {
          queued = run
          queuedId = id.toString()
        }
      }
    }

    @JavascriptInterface
    fun stop() {
      runOnUiThread {
        queued = null
        queuedId = null
        engine?.stop()
      }
    }

    fun shutdown() {
      engine?.shutdown()
      engine = null
      ready = false
    }
  }

  private val speech = Speech()

  override fun onDestroy() {
    speech.shutdown()
    super.onDestroy()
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
      val next = "{\"open\":$open,\"top\":${bars.top / d},\"right\":${bars.right / d},\"bottom\":${maxOf(0, bars.bottom - bottom) / d},\"left\":${bars.left / d}}"
      if (next != safe) {
        safe = next
        webView?.evaluateJavascript("window.dispatchEvent(new CustomEvent('overseer:insets',{detail:$next}))", null)
      }
      // WebView 139 and later also shrinks its visual viewport by the keyboard inset it receives.
      WindowInsetsCompat.Builder(insets).setInsets(WindowInsetsCompat.Type.ime(), androidx.core.graphics.Insets.NONE).build()
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
    webView.addJavascriptInterface(Insets(), "OverseerInsets")
    webView.addJavascriptInterface(speech, "OverseerTts")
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
