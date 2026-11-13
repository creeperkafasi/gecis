package dev.denizt.gecis

import android.accessibilityservice.AccessibilityService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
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
    }
}
