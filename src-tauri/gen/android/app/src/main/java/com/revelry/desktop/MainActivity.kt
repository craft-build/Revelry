package com.revelry.desktop

import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  // The system back gesture and button walk the webview history (chat → home)
  // instead of leaving the app, which is the TauriActivity default.
  override val handleBackNavigation: Boolean = true

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Edge-to-edge is mandatory when targeting Android 15+, and tao attaches
    // the webview straight to the content frame, so the status bar, display
    // cutouts and the soft keyboard must be padded out of the content area
    // here or the header and composer end up underneath them.
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val unsafe = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(unsafe.left, unsafe.top, unsafe.right, unsafe.bottom)
      insets
    }
  }
}
