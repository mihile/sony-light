package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.*
import android.content.Context
import android.media.AudioManager
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** On-device read test for already routed XM4s. Never requests a Classic profile. */
@SuppressLint("MissingPermission", "NewApi")
internal object Xm4AncRead {
    private val service = UUID.fromString("dc405470-a351-4a59-97d8-2e2e3b207fbb")
    private val tx = UUID.fromString("bfd869fa-a3f2-4c2f-bcff-3eb1ec80cead")
    private val rx = UUID.fromString("2a6b6575-faf6-418c-923f-ccd63a56d955")
    private val cccd = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    private val firmware = UUID.fromString("00002a26-0000-1000-8000-00805f9b34fb")
    private val dis = UUID.fromString("0000180a-0000-1000-8000-00805f9b34fb")
    private val role = UUID.fromString("43484152-2dab-3041-6972-6f6861424c45")

    fun run(ctx: Context): String {
        val mgr = ctx.getSystemService(BluetoothManager::class.java)
        val audio = ctx.getSystemService(AudioManager::class.java)
        val buds = mgr.adapter.bondedDevices.filter {
            it.name.orEmpty().startsWith("WF-1000XM4(LE Audio)_") &&
                mgr.getConnectedDevices(BluetoothProfile.GATT).contains(it)
        }
        check(buds.size == 2 && Xm4Live.routed(ctx, buds)) { "XM4 pair not active: ${buds.size}" }
        check(audio.mode == AudioManager.MODE_NORMAL && buds.all { it.bondState == BluetoothDevice.BOND_BONDED })
        return buds.joinToString(" ") { bud ->
            check(Xm4Live.routed(ctx, buds) && audio.mode == AudioManager.MODE_NORMAL)
            val label = bud.name.takeLast(1)
            label + "=" + runCatching { observe(ctx, bud) }.getOrElse { it.message.orEmpty() }
        } + " routed=${Xm4Live.routed(ctx, buds)}"
    }

    private fun observe(ctx: Context, bud: BluetoothDevice): String {
        val events = LinkedBlockingQueue<String>()
        val replies = LinkedBlockingQueue<ByteArray>()
        val cb = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                events.offer("connect $status $newState")
            }
            override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                events.offer("services $status")
            }
            override fun onCharacteristicRead(g: BluetoothGatt, ch: BluetoothGattCharacteristic,
                                              value: ByteArray, status: Int) {
                if (ch.uuid == firmware) events.offer("fw $status ${value.decodeToString().trimEnd('\u0000')}")
                if (ch.uuid == role) events.offer("state $status ${value.firstOrNull()}")
            }
            override fun onDescriptorWrite(g: BluetoothGatt, desc: BluetoothGattDescriptor, status: Int) {
                events.offer("cccd $status")
            }
            override fun onDescriptorRead(g: BluetoothGatt, desc: BluetoothGattDescriptor,
                                          status: Int, value: ByteArray) {
                events.offer("read $status ${value.joinToString()}")
            }
            override fun onCharacteristicWrite(g: BluetoothGatt, ch: BluetoothGattCharacteristic, status: Int) {
                events.offer("tx $status")
            }
            override fun onCharacteristicChanged(g: BluetoothGatt, ch: BluetoothGattCharacteristic,
                                                 value: ByteArray) {
                if (ch.uuid == rx)
                    replies.offer(value.copyOf())
            }
        }
        fun expect(want: String) {
            val actual = events.poll(2900, TimeUnit.MILLISECONDS)
            check(actual == want) { "expected $want got $actual" }
        }
        val g = bud.connectGatt(ctx, false, cb, BluetoothDevice.TRANSPORT_LE)
        try {
            expect("connect 0 2")
            check(g.discoverServices())
            expect("services 0")
            check(g.readCharacteristic(g.getService(dis).getCharacteristic(firmware)))
            expect("fw 0 2.3.1")
            val s = g.getService(service) ?: error("missing service")
            val mdr = g.services.any { it.uuid.toString().startsWith("5b833e20") }
            val ext = g.services.any { it.uuid.toString() == "55359092-b200-44af-bd68-eed97120a909" }
            check(g.readCharacteristic(s.getCharacteristic(role)))
            val state = events.poll(2600, TimeUnit.MILLISECONDS)
            check(state?.startsWith("state 0 ") == true) { "status unavailable: $state" }
            val ch = s.getCharacteristic(rx)
            check(g.setCharacteristicNotification(ch, true))
            val descriptor = ch.getDescriptor(cccd)
            check(g.readDescriptor(descriptor))
            val was = events.poll(2300, TimeUnit.MILLISECONDS)
            fun query(get: ByteArray): String {
                check(ctx.getSystemService(AudioManager::class.java).mode == AudioManager.MODE_NORMAL)
                check(bud.bondState == BluetoothDevice.BOND_BONDED)
                replies.clear()
                check(g.writeCharacteristic(s.getCharacteristic(tx), get,
                    BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == 0)
                expect("tx 0")
                val until = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(2300)
                var other = 0
                while (true) {
                    val response = replies.poll(until - System.nanoTime(), TimeUnit.NANOSECONDS)
                        ?: return if (other == 0) "timeout" else "unrelated($other)"
                    if (response.size >= 6 && response[0] == get[0] && response[1].toInt() == 0x5b &&
                        response[4] == get[4] && response[5] == get[5]) {
                        val length = (response[2].toInt() and 255) + ((response[3].toInt() and 255) shl 8)
                        if (length + 4 != response.size) return "partial"
                        if (get[5].toInt() == 9)
                            return response.take(12).joinToString("") { "%02x".format(it) }
                        // Retain only the expected shape and success status, never the contents.
                        return if (response.size == 17 && response[6].toInt() == 0) "ok" else "other"
                    }
                    other++
                }
            }
            check(was == "read 0 0, 0" || was == "read 0 1, 0")
            try {
                if (was == "read 0 0, 0") {
                    check(g.writeDescriptor(descriptor, byteArrayOf(1, 0)) == 0)
                    expect("cccd 0")
                }
                check(g.readDescriptor(descriptor))
                expect("read 0 1, 0")
                // A metadata query with a known reply on this model. No update session.
                Thread.sleep(550)
                val control = byteArrayOf(5, 0x5a, 3, 0, 0, 0x1c, 0)
                val before = query(control)
                val anc = query(byteArrayOf(5, 0x5a, 4, 0, 1, 9, 5, 0))
                val after = query(control)
                return "$state mdr=$mdr ext=$ext before=$before anc=$anc after=$after"
            } finally {
                if (was == "read 0 0, 0") {
                    check(g.writeDescriptor(descriptor, byteArrayOf(0, 0)) == 0)
                    expect("cccd 0")
                }
                check(g.readDescriptor(descriptor))
                expect(was!!)
                g.setCharacteristicNotification(ch, false)
            }
        } finally {
            g.close()
        }
    }
}
