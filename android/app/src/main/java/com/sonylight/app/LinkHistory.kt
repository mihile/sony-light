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
    private val connParam = Regex("""Conn_param update evt \(Intval:(\d+\.\d{2})ms""")
    private var previous: List<String>? = null
    var lateSide: String? = null
        private set
    var rejoining: String? = null
        private set
    var syncFailed: String? = null
        private set
    var latestHarmonicParam: String? = null
        private set
    var latestGmsConnect: Map<String, String> = emptyMap()
        private set

    fun formatStamp(now: LocalDateTime = LocalDateTime.now()): String = now.format(dates)

    private fun parseStamp(line: String, now: LocalDateTime): LocalDateTime? {
        val stamp = runCatching {
            LocalDateTime.parse("${now.year}-${line.take(18)}", dates)
        }.getOrNull() ?: return null
        val time = if (stamp > now.plusDays(1)) stamp.minusYears(1) else stamp
        return time.takeIf { it >= now.minusDays(7) && it <= now.plusSeconds(5) }
    }

    fun collect(lines: Sequence<String>, sides: Pair<String, String>, group: Int,
                now: LocalDateTime = LocalDateTime.now()): String? {
        val left = sides.first.takeLast(5)
        val right = sides.second.takeLast(5)
        rejoining = null
        syncFailed = null
        latestHarmonicParam = null
        latestGmsConnect = emptyMap()
        if (left.equals(right, true)) return null
        val fresh = sortedSetOf<String>()
        val driftCutoff = now.minusMinutes(10).format(dates)
        var newestHarmonic: String? = null
        var newestSafe50: String? = null
        val gmsByAddr = mutableMapOf<String, String>()
        for (line in lines) {
            if (line.length !in 25..512 || !line.startsWith("--", 18)) continue
            if ("--[BLE_STACK] Conn_param update evt (" in line) {
                val interval = connParam.find(line)?.groupValues?.get(1)
                val ts = interval?.let { parseStamp(line, now)?.format(dates) }
                if (ts != null && ts >= driftCutoff) {
                    if (interval == "30.00" || interval == "45.00") {
                        if (newestHarmonic == null || ts > newestHarmonic) newestHarmonic = ts
                    } else if (interval == "50.00") {
                        if (newestSafe50 == null || ts > newestSafe50) newestSafe50 = ts
                    }
                }
                continue
            }
            if ("--BtGatt.GattService clientConnect(com.google.android.gms)" in line) {
                val suffix = addr.find(line)?.groupValues?.get(1)
                val targetAddr = when {
                    left.equals(suffix, true) -> sides.first
                    right.equals(suffix, true) -> sides.second
                    else -> null
                }
                val ts = targetAddr?.let { parseStamp(line, now)?.format(dates) }
                if (targetAddr != null && ts != null && ts >= driftCutoff) {
                    val prev = gmsByAddr[targetAddr]
                    if (prev == null || ts > prev) gmsByAddr[targetAddr] = ts
                }
            }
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
            val time = parseStamp(line, now) ?: continue
            fresh.add("${time.format(dates)} $side $event")
        }
        latestHarmonicParam = newestHarmonic?.takeIf { newestSafe50 == null || it > newestSafe50 }
        latestGmsConnect = gmsByAddr
        // Use only the current dump to order control attempts. Never act on stored history.
        lateSide = lateJoin(fresh)
        rejoining = lostStream(fresh.filter {
            it.take(23) >= now.minusSeconds(65).format(dates) && it.take(23) <= now.format(dates)
        }, sides)
        val latest = fresh.filter { it.endsWith(" up") || " down " in it || it.endsWith("cis 1>2") }
        val cutoff90 = now.minusSeconds(90).format(dates)
        val failed = listOf("L" to sides.first, "R" to sides.second).singleOrNull { (side, _) ->
            val row = latest.lastOrNull { it[24].toString() == side }
            row != null && row.take(23) >= cutoff90 &&
                (row.endsWith(" down 62") || row.endsWith(" down 8"))
        }?.second
        syncFailed = listOf("L" to sides.first, "R" to sides.second).singleOrNull { (side, _) ->
            val row = latest.lastOrNull { it[24].toString() == side }
            row != null && row.take(23) >= cutoff90 && row.endsWith(" down 62")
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

/**
 * Detect a media CIS lost to a supervision timeout, followed by ACL recovery.
 * Samsung keeps both Java profiles connected during this sequence. Require
 * a matching CIS loss, not a failed initial connection or an old disk entry.
 */
internal fun lostStream(rows: List<String>, sides: Pair<String, String>): String? {
    val lost = rows.lastOrNull { it.endsWith(" cis 2>0") } ?: return null
    val side = lost[24]
    val peer = if (side == 'L') 'R' else 'L'
    val time = java.time.LocalTime.parse(lost.substring(11, 23))
    if (rows.none {
            it.endsWith(" $side down 8") && it.take(10) == lost.take(10) &&
                kotlin.math.abs(java.time.Duration.between(time,
                    java.time.LocalTime.parse(it.substring(11, 23))).toMillis()) <= 250
        }) return null
    val after = rows.filter { it.take(23) >= lost.take(23) }
    if (after.any { it.endsWith("pair timeout") || it.endsWith("cis 1>2") ||
            it.endsWith(" $peer up") || " $peer down " in it ||
            (" $side down " in it && !it.endsWith(" down 8") && !it.endsWith(" down 62")) }) return null
    val last = after.lastOrNull { it.endsWith(" up") || " down " in it } ?: return null
    if (!last.endsWith(" $side up")) return null
    return if (side == 'L') sides.first else sides.second
}
