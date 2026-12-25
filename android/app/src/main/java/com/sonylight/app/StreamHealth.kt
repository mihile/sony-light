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
        private val anyDevice = Regex("""Device \[([^\]]+)]\s*:""")
        private val cisEntry = Regex("""^cis id:\s*([01])\b.*?\baddr:\s*([^\s,]+)""", RegexOption.IGNORE_CASE)
        private val count = Regex("""== ASEs \((\d+)\):""")
        private val row = Regex("""^\d+\s+(true|false)\s+(sink|source)\s+(\d+)\s*/\s*\d+\s+\d+\s+\d+\s+\d+\s+(\w+)\s+\(0x\w+\)\s+(\w+)\s+\(0x\w+\)\s+(\w+)\s+\(0x\w+\)$""")

        /**
         * Resolves (leftMac, rightMac) for a 2-bud LE Audio group even when one bud is
         * disconnected or stuck in CONNECTED_AUTOCONNECT_GETTING_READY, so manual recovery
         * buttons stay available precisely when a bud fails to connect.
         */
        fun parsePairSides(lines: Sequence<String>, pair: List<Bud>): Pair<String, String>? {
            if (pair.size != 2 || pair[0].group < 0 || pair.any { it.group != pair[0].group }) return null
            val groupPrefix = "Group (gID): ${pair[0].group},"
            val section = lines.dropWhile { !it.contains("== Active Groups:") }
                .map { it.trim() }.filter { it.isNotEmpty() }.take(1200)
                .dropWhile { !it.contains(groupPrefix) }.drop(1)
                .takeWhile { !it.contains("Group (gID)") && !it.contains("PACS [") }.toList()
            var current: String? = null
            var left: String? = null
            var right: String? = null
            for (line in section) {
                if (line.contains("Device [")) {
                    val masked = anyDevice.find(line)?.groupValues?.get(1)
                    current = if (masked != null && masked.length == 17) {
                        pair.singleOrNull { it.address.endsWith(masked.takeLast(5), true) }?.address
                    } else null
                } else if (current != null && line.startsWith("Audio Locations: Sink=")) {
                    when (line.substringAfter('=').substringBefore(',').trim().lowercase()) {
                        "left" -> left = current
                        "right" -> right = current
                    }
                    current = null
                }
            }
            return if (left != null && right != null && !left.equals(right, true)) left to right else null
        }

        /** Read the current group's CIS table only. A reserved second CIS need not be streaming yet. */
        fun parseCis0Owner(
            lines: Sequence<String>, leftAddr: String, rightAddr: String, requireStereo: Boolean = false
        ): String? {
            if (leftAddr.length < 5 || rightAddr.length < 5) return null
            val leftTail = leftAddr.takeLast(5)
            val rightTail = rightAddr.takeLast(5)
            if (leftTail.equals(rightTail, ignoreCase = true)) return null
            val section = lines.dropWhile { !it.contains("== Active Groups:") }
                .map { it.trim() }.take(320)
                .dropWhile { !it.contains("Group (gID):") || !it.endsWith(", Enabled, Active (confirmed)") }
                .drop(1).takeWhile { !it.contains("Group (gID)") && !it.contains("PACS [") }
                .toList()
            if (section.none { it.startsWith("Current state: STREAMING ") && it.contains("target state: STREAMING ") }) return null
            fun side(masked: String?): String? = when {
                masked == null || masked.length != 17 -> null
                masked.endsWith(leftTail, true) -> "L"
                masked.endsWith(rightTail, true) -> "R"
                else -> null
            }
            val owners = mutableMapOf<String, String>()
            for (line in section.dropWhile { !it.startsWith("== CISes (") }.drop(1)) {
                if (!line.startsWith("cis id:")) break
                val match = cisEntry.find(line) ?: continue
                val (id, masked) = match.destructured
                val owner = side(masked) ?: continue
                if (owners.put(id, owner) != null) return null
            }
            val first = owners["0"] ?: return null
            if (requireStereo) {
                if (owners["1"] == null || owners["1"] == first) return null
                var current: String? = null
                val playing = mutableSetOf<String>()
                for (line in section) {
                    if (line.contains("Device [")) current = side(device.find(line)?.groupValues?.get(1))
                    val fields = row.matchEntire(line)?.groupValues ?: continue
                    if (!isStreamingSink(fields)) continue
                    val id = fields[3]
                    if (current == null || owners[id] != current || !playing.add(id)) return null
                }
                if (playing.size != 2) return null
            }
            return first
        }

        private fun isStreamingSink(fields: List<String>) =
            fields[1] == "true" && fields[2] == "sink" && fields[4] == "STREAMING" &&
                fields[5] == "CONNECTED" && fields[6] == "CONFIGURED"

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
                    if (isStreamingSink(fields)) {
                        playing = true
                    } else if (fields[4] !in listOf("IDLE", "CODEC_CONFIGURED", "QOS_CONFIGURED") ||
                        fields[5] != "IDLE" || fields[6] != "IDLE") {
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
