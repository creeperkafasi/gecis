package dev.denizt.gecis

import android.accessibilityservice.AccessibilityService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.accessibility.AccessibilityEvent

/**
 * An accessibility service only for its overlays: they draw over every app and the system bars without the "display
 * over other apps" permission, and hover reaches them. Its config denies it window content and keys; it acts on no
 * events. While it runs, [Gecis] serves the laptop.
 */
class EdgeService : AccessibilityService() {
    override fun onServiceConnected() = Gecis.start(this)
    override fun onUnbind(intent: Intent?): Boolean {
        Gecis.stop()
        return false
    }
    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit
    override fun onInterrupt() = Unit

    companion object {
        fun enabled(ctx: Context): Boolean {
            val me = ComponentName(ctx, EdgeService::class.java).flattenToString()
            return Settings.Secure.getString(ctx.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
                ?.split(':')?.any { it.equals(me, ignoreCase = true) } == true
        }

        /** Turns the service off and on again: a service the system killed stays "crashed", enabled but never
         *  rebound, until then. Needs WRITE_SECURE_SETTINGS (gecis grants it over adb); false without it. */
        fun restart(ctx: Context): Boolean {
            if (ctx.checkSelfPermission(android.Manifest.permission.WRITE_SECURE_SETTINGS) != PackageManager.PERMISSION_GRANTED) {
                return false
            }
            val key = Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES
            val me = ComponentName(ctx, EdgeService::class.java).flattenToString()
            val cr = ctx.contentResolver
            val others = Settings.Secure.getString(cr, key)?.split(':')
                ?.filter { it.isNotEmpty() && !it.equals(me, ignoreCase = true) }.orEmpty()
            Settings.Secure.putString(cr, key, others.joinToString(":"))
            // apart, or the system may only see the last write and never unbind
            Handler(Looper.getMainLooper()).postDelayed({
                Settings.Secure.putString(cr, key, (others + me).joinToString(":"))
            }, 500)
            return true
        }
    }
}
