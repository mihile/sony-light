package com.sonylight.app

/** Only the current LE Audio table counts. Never infer playback from historical events. */
internal data class StreamHealth(
    val left: String, val right: String, val leftPlaying: Boolean, val rightPlaying: Boolean,
    val media: Boolean
) {
    val missing: String?
        get() = when {
            !media || leftPlaying == rightPlaying -> null
            leftPlaying -> right
            else -> left
        }
    val stereo get() = media && leftPlaying && rightPlaying

    companion object {
        private val device = Regex("""Device \[([^\]]+)]\s*:\s*CONNECTED\b""")
        private val count = Regex("""== ASEs \((\d+)\):""")
        private val row = Regex("""^\d+\s+(true|false)\s+(sink|source)\s+\d+\s*/\s*\d+\s+\d+\s+\d+\s+\d+\s+(\w+)\s+\(0x\w+\)\s+(\w+)\s+\(0x\w+\)\s+(\w+)\s+\(0x\w+\)$""")

        fun parse(lines: Sequence<String>, pair: List<Bud>): StreamHealth? {
            if (pair.size != 2 || pair[0].group < 0 ||
                pair.any { it.group != pair[0].group || it.connected != true }) return null
            val group = "Group (gID): " + pair[0].group + ", Enabled, Active (confirmed)"
            val section = lines.dropWhile { !it.contains("== Active Groups:") }
                .map { it.trim() }.filter { it.isNotEmpty() }.take(160)
                .dropWhile { !it.contains(group) }.drop(1)
                .takeWhile { !it.contains("Group (gID)") && !it.contains("PACS [") }.toList()
            val media = section.any {
                it == "Configuration context type: MEDIA" || it == "Configuration context type: GAME"
            } &&
                section.any { it.startsWith("Current state: STREAMING ") && it.contains("target state: STREAMING ") } &&
                section.any { it.matches(Regex("""Num of devices:\s*2 \(2 connected\)""")) }
            val endpoints = mutableMapOf<String, Pair<String, Boolean>>()
            var current: String? = null
            var side: String? = null
            for ((index, line) in section.withIndex()) {
                if (line.contains("Device [")) {
                    val masked = device.find(line)?.groupValues?.get(1) ?: return null
                    if (masked.length != 17) return null
                    current = pair.singleOrNull { it.address.endsWith(masked.takeLast(5), true) }?.address
                        ?: return null
                    side = null
                }
                if (line.startsWith("Audio Locations: Sink=")) {
                    side = line.substringAfter('=').substringBefore(',').trim()
                }
                val n = count.matchEntire(line)?.groupValues?.get(1)?.toIntOrNull() ?: continue
                val addr = current ?: return null
                val ear = side ?: return null
                if (n !in 1..16 || ear in endpoints || section.getOrNull(index+1)?.contains("data_path_state") != true) return null
                var playing = false
                var sink = false
                for (i in 1..n) {
                    val fields = row.matchEntire(section.getOrNull(index + 1 + i) ?: return null)?.groupValues ?: return null
                    if (fields[2] != "sink") continue
                    sink = true
                    if (fields[1] == "true" && fields[3] == "STREAMING" &&
                        fields[4] == "CONNECTED" && fields[5] == "CONFIGURED") {
                        playing = true
                    } else if (fields[3] !in listOf("IDLE", "CODEC_CONFIGURED", "QOS_CONFIGURED") ||
                        fields[4] != "IDLE" || fields[5] != "IDLE") {
                        // Transitional and unknown states do not prove a missing stream.
                        return null
                    }
                }
                if (!sink) return null
                endpoints[ear] = addr to playing
                current = null
            }
            val left = endpoints["left"] ?: return null
            val right = endpoints["right"] ?: return null
            if (left.first == right.first || endpoints.size != 2) return null
            return StreamHealth(left.first, right.first, left.second, right.second, media)
        }
    }
}

internal class StreamPolicy {
    private var candidate: String? = null
    private var since = 0L
    private var last = 0L
    private val attempted = mutableSetOf<String>()
    private var healthySince: Long? = null
    val verifying get() = attempted.isNotEmpty()
    fun alreadyTried(address: String) = address in attempted

    fun observe(now: Long, health: StreamHealth?): String? {
        if (now - last > 9000) healthySince = null
        if (health?.stereo == true) {
            val start = healthySince ?: now.also { healthySince = it }
            if (now - start >= 4000) attempted.clear()
        } else {
            healthySince = null
        }
        val missing = health?.missing
        if (missing == null || missing != candidate || now - last > 9000) {
            candidate = missing
            since = now
        }
        last = now
        return missing?.takeIf { !alreadyTried(it) && now - since >= 4000 }
    }

    fun markAttempted(address: String) {
        attempted.add(address)
        candidate = null
        healthySince = null
    }
}
