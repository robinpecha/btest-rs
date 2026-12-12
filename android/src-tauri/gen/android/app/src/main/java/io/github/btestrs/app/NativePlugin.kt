package io.github.btestrs.app

// Native helpers for the Rust side (src-tauri/src/native.rs, called via run_mobile_plugin).
// No capability exposes these commands to the web view.
//  - encrypt/decrypt: profile and server passwords are sealed with an AES-256-GCM key that lives in the
//    Android Keystore (non-exportable). Only base64(iv || ciphertext+tag) is stored on disk. Plain text is
//    never logged; errors carry only the exception type.
//  - shareFile: Android share sheet for an exported CSV (FileProvider, cache/exports only).
//  - takeLaunchAction: pending action from the Quick Settings tile, launcher shortcut or widget.
//  - updateWidget, keepScreenOn, pinShortcut.

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.view.WindowManager
import androidx.core.content.FileProvider
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.KeyStore
import java.util.Arrays
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@TauriPlugin
class NativePlugin(private val activity: Activity) : Plugin(activity) {
  companion object {
    const val ACTION_QUICK_TEST = "io.github.btestrs.app.QUICK_TEST"
    private const val ALIAS = "btest-password-key-v1"
    private const val STORE = "AndroidKeyStore"
    private const val TRANSFORM = "AES/GCM/NoPadding"
    private const val IV_LEN = 12

    @Volatile
    var pendingAction: String? = null
  }

  private fun existingKey(): SecretKey? {
    val ks = KeyStore.getInstance(STORE).apply { load(null) }
    return (ks.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey
  }

  private fun keyForSeal(): SecretKey = existingKey() ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE).run {
    init(
      KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        .setKeySize(256)
        .setRandomizedEncryptionRequired(true)
        .build()
    )
    generateKey()
  }

  /** data = plain text → data = base64(iv || ciphertext) */
  @Command
  fun encrypt(invoke: Invoke) {
    var plain: ByteArray? = null
    try {
      plain = (invoke.getArgs().getString("data", "") ?: "").toByteArray(Charsets.UTF_8)
      val c = Cipher.getInstance(TRANSFORM)
      c.init(Cipher.ENCRYPT_MODE, keyForSeal())
      val out = c.iv + c.doFinal(plain)
      invoke.resolve(JSObject().put("data", Base64.encodeToString(out, Base64.NO_WRAP)))
    } catch (e: Exception) {
      invoke.reject("Keystore encryption failed (${e.javaClass.simpleName})")
    } finally {
      plain?.let { Arrays.fill(it, 0) }
    }
  }

  /** data = base64(iv || ciphertext) → data = plain text */
  @Command
  fun decrypt(invoke: Invoke) {
    try {
      val key = existingKey()
      if (key == null) {
        invoke.reject("Keystore key missing (app data reset?) — enter the password again")
        return
      }
      val raw = Base64.decode(invoke.getArgs().getString("data", "") ?: "", Base64.NO_WRAP)
      if (raw.size < IV_LEN + 16) {
        invoke.reject("stored password is corrupted — enter it again")
        return
      }
      val c = Cipher.getInstance(TRANSFORM)
      c.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, raw.copyOfRange(0, IV_LEN)))
      val plain = c.doFinal(raw, IV_LEN, raw.size - IV_LEN)
      val text = String(plain, Charsets.UTF_8)
      Arrays.fill(plain, 0)
      invoke.resolve(JSObject().put("data", text))
    } catch (e: Exception) {
      invoke.reject("Keystore decryption failed (${e.javaClass.simpleName}) — enter the password again")
    }
  }

  @Command
  fun shareFile(invoke: Invoke) {
    try {
      val args = invoke.getArgs()
      val file = File(args.getString("path", "") ?: "")
      val exports = File(activity.cacheDir, "exports").canonicalFile
      if (!file.isFile || file.canonicalFile.parentFile != exports) {
        invoke.reject("only exported files can be shared")
        return
      }
      val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)
      val send = Intent(Intent.ACTION_SEND).apply {
        type = args.getString("mime", "text/csv")
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_SUBJECT, file.name)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      val chooser = Intent.createChooser(send, args.getString("title", "Share"))
      activity.runOnUiThread { activity.startActivity(chooser) }
      invoke.resolve(JSObject())
    } catch (e: Exception) {
      invoke.reject("share failed (${e.javaClass.simpleName})")
    }
  }

  @Command
  fun takeLaunchAction(invoke: Invoke) {
    val a = pendingAction
    pendingAction = null
    invoke.resolve(JSObject().put("action", a))
  }

  @Command
  fun updateWidget(invoke: Invoke) {
    val args = invoke.getArgs()
    BtestWidget.save(
      activity,
      args.getString("title", "") ?: "",
      args.getString("line1", "") ?: "",
      args.getString("line2", "") ?: ""
    )
    val mgr = AppWidgetManager.getInstance(activity)
    val ids = mgr.getAppWidgetIds(ComponentName(activity, BtestWidget::class.java))
    for (id in ids) BtestWidget.render(activity, mgr, id)
    invoke.resolve(JSObject())
  }

  @Command
  fun keepScreenOn(invoke: Invoke) {
    val on = invoke.getArgs().getBoolean("on", false)
    activity.runOnUiThread {
      if (on) activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      else activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }
    invoke.resolve(JSObject())
  }

  @Command
  fun pinShortcut(invoke: Invoke) {
    try {
      if (!ShortcutManagerCompat.isRequestPinShortcutSupported(activity)) {
        invoke.resolve(JSObject().put("requested", false))
        return
      }
      val info = ShortcutInfoCompat.Builder(activity, "quick-test-pinned")
        .setShortLabel(activity.getString(R.string.shortcut_quick_short))
        .setLongLabel(activity.getString(R.string.shortcut_quick_long))
        .setIcon(IconCompat.createWithResource(activity, R.mipmap.ic_launcher))
        .setIntent(Intent(ACTION_QUICK_TEST).setClass(activity, MainActivity::class.java))
        .build()
      val ok = ShortcutManagerCompat.requestPinShortcut(activity, info, null)
      invoke.resolve(JSObject().put("requested", ok))
    } catch (e: Exception) {
      invoke.reject("pin shortcut failed (${e.javaClass.simpleName})")
    }
  }
}
