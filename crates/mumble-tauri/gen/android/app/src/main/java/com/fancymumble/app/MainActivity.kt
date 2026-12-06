package com.fancymumble.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {

    companion object {
        private const val REQUEST_RECORD_AUDIO = 1
        const val EXTRA_CHANNEL_ID = "channel_id"
    }

    private var appWebView: WebView? = null

    override fun onWebViewCreate(webView: WebView) {
        super.onWebViewCreate(webView)
        appWebView = webView

        ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            val density = view.resources.displayMetrics.density.coerceAtLeast(1f)
            val topDp = bars.top / density
            val bottomDp = bars.bottom / density
            val leftDp = bars.left / density
            val rightDp = bars.right / density
            val js = """
                (function() {
                  var s = document.documentElement.style;
                  s.setProperty('--android-inset-top', '${topDp}px');
                  s.setProperty('--android-inset-bottom', '${bottomDp}px');
                  s.setProperty('--android-inset-left', '${leftDp}px');
                  s.setProperty('--android-inset-right', '${rightDp}px');
                })();
            """.trimIndent()
            webView.post { webView.evaluateJavascript(js, null) }
            insets
        }
        ViewCompat.requestApplyInsets(webView)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)

        // Ensure the "messages" notification channel exists before any
        // FCM message can arrive (required on Android 8+).
        FcmService.ensureChannel(this)

        // Request microphone (and Bluetooth connect on Android 12+) permissions at launch
        // so Oboe audio capture and headset routing work when the user unmutes.
        val missingPermissions = mutableListOf<String>()
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
            != PackageManager.PERMISSION_GRANTED
        ) {
            missingPermissions.add(Manifest.permission.RECORD_AUDIO)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.BLUETOOTH_CONNECT)
            != PackageManager.PERMISSION_GRANTED
        ) {
            missingPermissions.add(Manifest.permission.BLUETOOTH_CONNECT)
        }
        if (missingPermissions.isNotEmpty()) {
            ActivityCompat.requestPermissions(
                this,
                missingPermissions.toTypedArray(),
                REQUEST_RECORD_AUDIO
            )
        }

        // Route the system back gesture / hardware back key through the WebView's
        // layered back stack (closes modals/sheets/drawer or navigates back from
        // subpages). Only background the task when nothing at root consumes it.
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                val wv = appWebView
                if (wv == null) {
                    moveTaskToBack(true)
                    return
                }
                wv.evaluateJavascript("window.__fancyHandleBack ? window.__fancyHandleBack() : false") { result ->
                    if (result != "true") {
                        moveTaskToBack(true)
                    }
                }
            }
        })

        // Handle channel navigation from notification tap at cold start.
        handleChannelIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleChannelIntent(intent)
    }

    /**
     * If the intent carries an [EXTRA_CHANNEL_ID], notify the Rust
     * backend via the Tauri plugin so the frontend can navigate to
     * the correct channel.
     */
    private fun handleChannelIntent(intent: Intent?) {
        val channelId = intent?.getIntExtra(EXTRA_CHANNEL_ID, -1) ?: -1
        if (channelId >= 0) {
            ConnectionServicePlugin.navigateToChannel(channelId)
            // Clear the extra so re-delivery does not re-navigate.
            intent?.removeExtra(EXTRA_CHANNEL_ID)
        }
    }
}