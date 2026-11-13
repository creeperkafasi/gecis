package dev.denizt.gecis

import android.app.Activity
import android.os.Bundle
import android.widget.Toast

/**
 * One of the NFC stickers on the back of the laptop's lid, touched: its URI record (`gecis://side/top`, `…/left`,
 * `…/right`, `…/bottom`) says on which side of the laptop's screen the phone now is. Remembered and passed on to gecis
 * by [Gecis.setSide] (the laptop hears it if connected); no UI of its own (Theme.NoDisplay, finished in onCreate).
 */
class GecisTag : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = intent?.data
        val side = uri?.takeIf { it.scheme == "gecis" && it.host == "side" }?.lastPathSegment
        if (side != null && side in Gecis.SIDES) {
            Gecis.setSide(this, side)
            val where = when (side) { "top" -> "above"; "bottom" -> "below"; else -> "$side of" }
            Toast.makeText(this, "Phone is $where the computer", Toast.LENGTH_SHORT).show()
        }
        finish()
    }
}
