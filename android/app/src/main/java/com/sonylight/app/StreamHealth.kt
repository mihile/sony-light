package com.sonylight.app

internal fun hasLeAudioServices(services: Set<java.util.UUID>) =
    listOf("184e", "1850").all { id ->
        java.util.UUID.fromString("0000$id-0000-1000-8000-00805f9b34fb") in services
    }

/** Only the current LE Audio table counts. Never infer playback from historical events. */
internal data class StreamHealth(
    val left: String, val right: String, val leftPlaying: Boolean, val rightPlaying: Boolean,
    val media: Boolean,
    val absentLink: String? = null,
    // Android may keep the ACL while the LE Audio client has rejected the
    // service database. Opening another GATT link cannot fix this state.
    val detachedProfile: String? = null
) {
    val missing: String?
        get() = when {
            !media || leftPlaying == rightPlaying -> null
            leftPlaying -> right
            else -> left
        }
    val stereo get() = media && leftPlaying && rightPlaying
    val missingSide get() = missing?.let {
        if (it == left) AppLocale.tr("왼쪽", "Left") else AppLocale.tr("오른쪽", "Right")
    }

    companion object {
        private val device = Regex("""Device \[([^\]]+)]\s*:\s*CONNECTED\b""")
        private val anyDevice = Regex("""Device \[([^\]]+)]\s*:""")
        private val awaitingLink = Regex(
            """Device \[([^\]]+)]\s*:\s*CONNECTING_AUTOCONNECT \(0x(?:07|70)\),.*\bconn_id: -1, acl_handle: 65535\b"""
        )
        private val detached = Regex(
            """Device \[([^\]]+)]\s*:\s*DISCONNECTED \(0x00\),.*\bconn_id: -1, acl_handle: (\d+), mtu: 0\b"""
        )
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

        private fun isStreamingSink(fields: List<String>) =
            fields[1] == "true" && fields[2] == "sink" && fields[4] == "STREAMING" &&
                fields[5] == "CONNECTED" && fields[6] == "CONFIGURED"

        // Keep this separate from parse(): a returning ACL is not proof of
        // a usable profile and must never trigger a disconnect or cache flush.
        fun rejoiningLink(lines: List<String>, pair: List<Bud>, target: String): Boolean {
            if (pair.size != 2 || pair.any { it.connected != true || it.group < 0 ||
                    it.group != pair.first().group } || pair.count { it.address == target } != 1) return false
            val group = "Group (gID): ${pair.first().group}, Enabled, Active (confirmed)"
            val section = lines.asSequence().dropWhile { "== Active Groups:" !in it }
                .map { it.trim() }.dropWhile { group !in it }.drop(1)
                .takeWhile { "Group (gID)" !in it && "PACS [" !in it }.toList()
            if (section.none { it.startsWith("Current state: STREAMING ") && "target state: STREAMING " in it }
                || section.none { it == "Configuration context type: MEDIA" || it == "Configuration context type: GAME" }
                || section.none { it.matches(Regex("""Num of devices:\s*2 \(1 connected\)""")) }) return false
            var current: String? = null
            var peerStreaming = false
            val seen = mutableSetOf<String>()
            for (line in section) {
                if ("Device [" in line) {
                    val id = anyDevice.find(line)?.groupValues?.get(1) ?: return false
                    current = pair.singleOrNull { id.length == 17 && it.address.endsWith(id.takeLast(5), true) }
                        ?.address ?: return false
                    if (!seen.add(current)) return false
                    if (current == target) {
                        val handle = Regex("""conn_id: \d+, acl_handle: (\d+)""").find(line)
                            ?.groupValues?.get(1)?.toIntOrNull()
                        if ("]: CONNECTED_AUTOCONNECT_GETTING_READY " !in line || ", Encrypted," !in line ||
                            handle !in 0..0xeff) return false
                    } else if (!device.containsMatchIn(line)) return false
                }
                if (row.matchEntire(line)?.groupValues?.let { isStreamingSink(it) } == true) {
                    if (current == null || current == target) return false
                    peerStreaming = true
                }
            }
            return peerStreaming && seen.size == 2
        }

        fun parse(lines: Sequence<String>, pair: List<Bud>): StreamHealth? {
            if (pair.size != 2 || pair[0].group < 0 ||
                pair.any { it.group != pair[0].group || it.connected != true }) return null
            val group = "Group (gID): " + pair[0].group + ", Enabled, Active (confirmed)"
            val section = lines.dropWhile { !it.contains("== Active Groups:") }
                .map { it.trim() }.filter { it.isNotEmpty() }.take(160)
                .dropWhile { !it.contains(group) }.drop(1)
                .takeWhile { !it.contains("Group (gID)") && !it.contains("PACS [") }.toList()
            // Samsung can keep reporting CONNECTED for both Java devices after
            // the controller has timed out one LE link. Require the native
            // group count, missing handles and an active peer to agree.
            val oneLink = section.any { it.matches(Regex("""Num of devices:\s*2 \(1 connected\)""")) }
            val media = section.any {
                it == "Configuration context type: MEDIA" || it == "Configuration context type: GAME"
            } &&
                section.any { it.startsWith("Current state: STREAMING ") && it.contains("target state: STREAMING ") } &&
                (oneLink || section.any { it.matches(Regex("""Num of devices:\s*2 \(2 connected\)""")) })
            val endpoints = mutableMapOf<String, Pair<String, Boolean>>()
            var absent: String? = null
            var detachedAddress: String? = null
            var current: String? = null
            var side: String? = null
            for ((index, line) in section.withIndex()) {
                if (line.contains("Device [")) {
                    val offline = awaitingLink.find(line)
                    val stale = detached.find(line)
                    if (stale != null && stale.groupValues[2].toIntOrNull() !in 0..0xeff) return null
                    if ((offline != null || stale != null) &&
                        (!oneLink || absent != null || detachedAddress != null)) return null
                    val masked = (offline ?: stale ?: device.find(line))?.groupValues?.get(1) ?: return null
                    if (masked.length != 17) return null
                    current = pair.singleOrNull { it.address.endsWith(masked.takeLast(5), true) }?.address
                        ?: return null
                    if (offline != null) absent = current
                    if (stale != null) detachedAddress = current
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
            val result = StreamHealth(left.first, right.first, left.second, right.second, media, absent, detachedAddress)
            if (oneLink && (result.missing == null || result.missing != (absent ?: detachedAddress))) return null
            return result
        }
    }
}

internal class StreamPolicy {
    private var setupRechecks = 0

    // The first dump can land between the player start and CIS setup.
    // Retry just the observation, never an audio command.
    fun recheckSetup(health: StreamHealth?): Boolean {
        if (health?.media == true) {
            setupRechecks = 0
            return false
        }
        if (setupRechecks >= 2) return false
        setupRechecks++
        return true
    }

    fun endPlayback() {
        setupRechecks = 0
    }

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
        // Java reports both profiles connected. If the native client is still
        // auto-connecting or rejected one profile, a direct GATT probe can open
        // the control-only server. Leave that link to the system LE client.
        val missing = health?.takeIf { it.detachedProfile == null && it.absentLink == null }?.missing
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
