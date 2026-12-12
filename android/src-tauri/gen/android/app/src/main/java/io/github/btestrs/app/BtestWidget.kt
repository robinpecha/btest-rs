package io.github.btestrs.app

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.Context
import android.content.Intent
import android.widget.RemoteViews

/** Home-screen widget: last test result (written by NativePlugin.updateWidget) and a "run again" button. */
class BtestWidget : AppWidgetProvider() {
  companion object {
    private const val PREFS = "btest_widget"

    fun save(ctx: Context, title: String, line1: String, line2: String) {
      ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
        .putString("title", title).putString("line1", line1).putString("line2", line2).apply()
    }

    fun render(ctx: Context, mgr: AppWidgetManager, id: Int) {
      val p = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      val v = RemoteViews(ctx.packageName, R.layout.widget_btest)
      v.setTextViewText(R.id.widget_title, p.getString("title", null) ?: ctx.getString(R.string.widget_empty_title))
      v.setTextViewText(R.id.widget_line1, p.getString("line1", null) ?: ctx.getString(R.string.widget_empty_line))
      v.setTextViewText(R.id.widget_line2, p.getString("line2", null) ?: "")
      val open = Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      v.setOnClickPendingIntent(
        R.id.widget_root,
        PendingIntent.getActivity(ctx, 10, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
      )
      val run = Intent(NativePlugin.ACTION_QUICK_TEST).setClass(ctx, MainActivity::class.java)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
      v.setOnClickPendingIntent(
        R.id.widget_run,
        PendingIntent.getActivity(ctx, 11, run, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
      )
      mgr.updateAppWidget(id, v)
    }
  }

  override fun onUpdate(ctx: Context, mgr: AppWidgetManager, ids: IntArray) {
    for (id in ids) render(ctx, mgr, id)
  }
}
