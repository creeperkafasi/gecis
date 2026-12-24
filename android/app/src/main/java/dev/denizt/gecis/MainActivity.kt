package dev.denizt.gecis

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.GridLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Status and setup: is the edge service on and running (and a button to its settings, or to restart it), is the app spared battery optimization (so
 * the system doesn't kill the service), is the laptop connected, and which side of the laptop's screen the phone is
 * on, settable here as well as by the NFC stickers.
 */
class MainActivity : Activity() {
    private lateinit var service: TextView
    private lateinit var serviceButton: Button
    private lateinit var restartButton: Button
    private lateinit var battery: TextView
    private lateinit var batteryButton: Button
    private lateinit var laptop: TextView
    private val sides = mutableMapOf<String, Button>()

    private val d get() = resources.displayMetrics.density
    private fun dp(v: Int) = (v * d).toInt()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(24), dp(56), dp(24), dp(32))
        }
        col.addView(text("Gecis", 30f, TEXT, bold = true))
        col.addView(text("Push your computer's pointer through the edge of its screen to bring it here.", 15f, SUBTEXT), gap(4))

        col.addView(text("EDGE SERVICE", 12f, OVERLAY, bold = true), gap(28))
        service = text("", 16f, TEXT)
        col.addView(service, gap(6))
        serviceButton = button("Open accessibility settings") {
            startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
        }
        col.addView(serviceButton, gap(10))
        restartButton = button("Restart edge service") {
            if (EdgeService.restart(this)) {
                service.text = "Restarting…"
                service.postDelayed({ refresh() }, 1500)
            } else {
                startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) // no permission: turn it off and on there
            }
        }
        col.addView(restartButton, gap(10))

        col.addView(text("BATTERY", 12f, OVERLAY, bold = true), gap(28))
        battery = text("", 16f, TEXT)
        col.addView(battery, gap(6))
        batteryButton = button("Turn off battery optimization") {
            val ask = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName"))
            val details = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName"))
            startActivity(if (ask.resolveActivity(packageManager) != null) ask else details)
        }
        col.addView(batteryButton, gap(10))

        col.addView(text("COMPUTER", 12f, OVERLAY, bold = true), gap(28))
        laptop = text("", 16f, TEXT)
        col.addView(laptop, gap(6))

        col.addView(text("THIS PHONE IS…", 12f, OVERLAY, bold = true), gap(28))
        // laid out as the phone would sit around the computer's screen
        val grid = GridLayout(this).apply { columnCount = 3; rowCount = 3 }
        fun cell(side: String, label: String, row: Int, column: Int) {
            val b = button(label) { Gecis.setSide(this, side); refresh() }
            sides[side] = b
            grid.addView(b, GridLayout.LayoutParams(GridLayout.spec(row), GridLayout.spec(column)).apply {
                width = dp(96); setMargins(dp(4), dp(4), dp(4), dp(4))
            })
        }
        cell("top", "above", 0, 1)
        cell("left", "left", 1, 0)
        grid.addView(TextView(this).apply {
            text = "screen"; gravity = Gravity.CENTER; setTextColor(OVERLAY); typeface = Typeface.MONOSPACE
            background = GradientDrawable().apply { setStroke(dp(2), OVERLAY); cornerRadius = dp(8).toFloat() }
        }, GridLayout.LayoutParams(GridLayout.spec(1), GridLayout.spec(1)).apply {
            width = dp(96); height = dp(56); setMargins(dp(4), dp(4), dp(4), dp(4))
        })
        cell("right", "right", 1, 2)
        cell("bottom", "below", 2, 1)
        col.addView(grid, gap(10))

        col.addView(text("NFC STICKERS", 12f, OVERLAY, bold = true), gap(28))
        col.addView(text(
            "Touch the phone to a sticker on the back of the lid to set this. Each holds one URI record:\n\n" +
                "top        gecis://side/top\n" +
                "right      gecis://side/right\n" +
                "left       gecis://side/left\n\n" +
                "From behind the lid, left and right swap: the \"right\" sticker sits behind the screen's right " +
                "edge, on your left as you face the back.",
            14f, SUBTEXT, mono = true,
        ), gap(8))

        col.addView(text("ON THE COMPUTER", 12f, OVERLAY, bold = true), gap(28))
        col.addView(text("sudo gecis\n\nwith this phone reachable over adb.", 14f, SUBTEXT, mono = true), gap(8))

        setContentView(ScrollView(this).apply { addView(col) })
    }

    override fun onResume() {
        super.onResume()
        Gecis.onChange = { refresh() }
        refresh()
    }

    override fun onPause() {
        super.onPause()
        Gecis.onChange = null
    }

    private fun refresh() {
        val on = EdgeService.enabled(this)
        val running = on && Gecis.running
        service.text = when {
            running -> "On"
            on -> "On, but not running: the system stopped it"
            else -> "Off: turn on \"Gecis edge\" under Installed apps / Downloaded apps"
        }
        service.setTextColor(if (running) GREEN else PEACH)
        serviceButton.visibility = if (on) View.GONE else View.VISIBLE
        restartButton.visibility = if (on) View.VISIBLE else View.GONE
        val spared = getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName)
        battery.text = if (spared) "Unrestricted" else "Optimized: the system may kill the edge service"
        battery.setTextColor(if (spared) GREEN else PEACH)
        batteryButton.visibility = if (spared) View.GONE else View.VISIBLE
        laptop.text = when {
            Gecis.connected -> "Connected"
            running -> "Not connected: run gecis on the computer"
            else -> "Not connected (the edge service isn't running)"
        }
        laptop.setTextColor(if (Gecis.connected) GREEN else SUBTEXT)
        val current = Gecis.side(this)
        for ((side, b) in sides) {
            val chosen = side == current
            b.setTextColor(if (chosen) BASE else TEXT)
            b.background = GradientDrawable().apply {
                cornerRadius = dp(8).toFloat()
                setColor(if (chosen) GREEN else SURFACE)
            }
        }
    }

    private fun gap(top: Int) = LinearLayout.LayoutParams(
        LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT,
    ).apply { topMargin = dp(top) }

    private fun text(s: String, size: Float, color: Int, bold: Boolean = false, mono: Boolean = false) = TextView(this).apply {
        text = s
        textSize = size
        setTextColor(color)
        typeface = Typeface.create(if (mono) Typeface.MONOSPACE else Typeface.DEFAULT, if (bold) Typeface.BOLD else Typeface.NORMAL)
    }

    private fun button(label: String, onClick: () -> Unit) = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(TEXT)
        stateListAnimator = null
        background = GradientDrawable().apply { cornerRadius = dp(8).toFloat(); setColor(SURFACE) }
        setOnClickListener { onClick() }
    }

    companion object {
        // Catppuccin Mocha
        val BASE = Color.rgb(0x1E, 0x1E, 0x2E)
        val SURFACE = Color.rgb(0x31, 0x32, 0x44)
        val OVERLAY = Color.rgb(0x6C, 0x70, 0x86)
        val TEXT = Color.rgb(0xCD, 0xD6, 0xF4)
        val SUBTEXT = Color.rgb(0xA6, 0xAD, 0xC8)
        val GREEN = Color.rgb(0xA6, 0xE3, 0xA1)
        val PEACH = Color.rgb(0xFA, 0xB3, 0x87)
    }
}
