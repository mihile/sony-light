package com.sonylight.app

import java.io.File
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter

internal fun allowTemporaryLink(target: String, failed: String?, health: StreamHealth?) =
    !target.equals(failed, true) && health?.detachedProfile == null && health?.stereo != true

internal fun confirmedPair(command: String, sides: Pair<String, String>?, current: List<String>): Boolean =
    sides != null && sides.first.isNotBlank() && sides.second.isNotBlank() &&
        !sides.first.equals(sides.second, true) && current.size == 2 &&
        current.toSet() == setOf(sides.first, sides.second) &&
        command == "pair|${sides.first}|${sides.second}"

// A timeout followed by a failed retry can leave one stream running before the
// peer even has an ACL. Recreating both CIS on those ACLs did not restore sound.
// This is a hint for the user, never evidence that a bud is silent.
internal fun lateJoin(rows: Collection<String>): String? {
    val attempt = rows.lastOrNull { it.endsWith(" pair timeout") } ?: return null
    val events = rows.filter { it > attempt }
    val first = events.firstOrNull { it.endsWith(" cis 1>2") } ?: return null
    val side = if (first[24] == 'R') "L" else "R"
    val retry = events.lastOrNull { it < first && (it.endsWith(" $side down 62") || it.endsWith(" $side down 8")) }
        ?: return null
    val up = events.firstOrNull { it > retry && it.endsWith(" $side up") } ?: return null
    if (up <= first || events.none { it > up && it.endsWith(" $side cis 1>2") }) return null
    if (events.any { it > first && (" down " in it || (it.endsWith(" up") && it != up)) }) return null
    return side
}

/** Samsung's event ring survives the short logcat window. Never retain a raw line. */
internal class LinkHistory(private val file: File) {
    private val dates = DateTimeFormatter.ofPattern("uuuu-MM-dd HH:mm:ss.SSS", java.util.Locale.ROOT)
    private val addr = Regex("""(?i)(?:[0-9a-fx]{2}:){4}([0-9a-f]{2}:[0-9a-f]{2})""")
    private val reason = Regex("""Reason\[(\d{1,3})]""")
    private val signal = Regex("""RSSI of \[(-?\d{1,3})]""")
    private val cis = Regex("""CIS ([0-2]) to ([0-2]),""")
    private var previous: List<String>? = null
    var lateSide: String? = null
        private set

    fun collect(lines: Sequence<String>, sides: Pair<String, String>, group: Int,
                now: LocalDateTime = LocalDateTime.now()): String? {
        val left = sides.first.takeLast(5)
        val right = sides.second.takeLast(5)
        if (left.equals(right, true)) return null
        val fresh = sortedSetOf<String>()
        for (line in lines) {
            if (line.length !in 25..512 || !line.startsWith("--", 18)) continue
            val event = when {
                "--LEAC-SetStateTimeout group id $group," in line && "Target: STREAMING" in line -> "timeout"
                "--LEAD-ConfigureAses " in line && "dir Sink" in line -> "configure"
                "--LEASM-" in line && " CIS " in line -> cis.find(line)?.let { "cis ${it.groupValues[1]}>${it.groupValues[2]}" }
                "--BtGatt.GattService clientConnect(" in line && "isDirect=true" in line -> when {
                    "(com.google.android.gms)" in line -> "direct gms"
                    "(com.sonylight.app)" in line -> "direct app"
                    else -> null
                }
                "--[BLE_STACK]" !in line -> null
                "BLE Link Disconnected." in line -> reason.find(line)?.let { "down ${it.groupValues[1]}" }
                "LE Enhanced Connection Complete. status[SUCCESS" in line -> "up"
                "established with an RSSI" in line -> signal.find(line)?.let { "rssi ${it.groupValues[1]}" }
                else -> null
            } ?: continue
            val suffix = addr.find(line)?.groupValues?.get(1)
            val side = when {
                event == "timeout" -> "pair"
                left.equals(suffix, true) -> "L"
                right.equals(suffix, true) -> "R"
                else -> continue
            }
            val stamp = runCatching {
                LocalDateTime.parse("${now.year}-${line.take(18)}", dates)
            }.getOrNull() ?: continue
            val time = if (stamp > now.plusDays(1)) stamp.minusYears(1) else stamp
            if (time < now.minusDays(7) || time > now.plusSeconds(5)) continue
            fresh.add("${time.format(dates)} $side $event")
        }
        // Use only the current dump to order control attempts. Never act on stored history.
        lateSide = lateJoin(fresh)
        val latest = fresh.filter { it.endsWith(" up") || " down " in it || it.endsWith("cis 1>2") }
        val failed = listOf("L" to sides.first, "R" to sides.second).singleOrNull { (side, _) ->
            val row = latest.lastOrNull { it[24].toString() == side }
            row != null && row.take(23) >= now.minusSeconds(90).format(dates) &&
                (row.endsWith(" down 62") || row.endsWith(" down 8"))
        }?.second
        if (fresh.isNotEmpty()) {
            val old = previous ?: if (file.exists()) file.readLines() else emptyList()
            val cutoff = now.minusDays(7).format(dates)
            val rows = (old + fresh).toSortedSet().filter { it >= cutoff }.takeLast(2048)
            if (rows != old) {
                val tmp = File(file.parentFile, file.name + ".tmp")
                tmp.writeText(rows.joinToString("\n", postfix = "\n"))
                java.nio.file.Files.move(tmp.toPath(), file.toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING)
            }
            previous = rows
        }
        return failed
    }
}
