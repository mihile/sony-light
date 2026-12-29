package com.sonylight.app

import android.os.SystemClock
import androidx.annotation.RequiresApi
import java.io.BufferedReader
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

/**
 * The Bluetooth service can still hold the stdout pipe after dumpsys -t exits.
 * Only the reader may block on that pipe. Discard a delayed sample even when
 * Android froze the app while the child was running. Never persist raw output.
 */
@RequiresApi(33)
internal object BluetoothDump {
    private val reading = AtomicBoolean()
    private class Buffer : ByteArrayOutputStream(3 * 1024 * 1024) {
        fun reader() = ByteArrayInputStream(buf, 0, count).bufferedReader()
    }

    fun <T> read(parse: (BufferedReader) -> T): T =
        run(ProcessBuilder("/system/bin/dumpsys", "-t", "3", "bluetooth_manager"), 3500, parse)

    internal fun <T> run(builder: ProcessBuilder, timeoutMs: Long, parse: (BufferedReader) -> T): T {
        val started = SystemClock.elapsedRealtime()
        if (!reading.compareAndSet(false, true)) throw TimeoutException()
        val process = AtomicReference<Process>()
        val task = FutureTask {
            val proc = builder.redirectErrorStream(true).start()
            process.set(proc)
            try {
                if (Thread.currentThread().isInterrupted) throw InterruptedException()
                val output = Buffer()
                proc.inputStream.use { input ->
                    val chunk = ByteArray(32768)
                    while (!Thread.currentThread().isInterrupted) {
                        val count = input.read(chunk)
                        if (count < 0) break
                        check(output.size() + count <= 12 * 1024 * 1024)
                        output.write(chunk, 0, count)
                    }
                }
                check(!Thread.currentThread().isInterrupted && proc.waitFor() == 0)
                output
            } finally {
                if (proc.isAlive) proc.destroyForcibly()
            }
        }
        thread(name = "SonyLE-read", isDaemon = true) {
            try { task.run() } finally { reading.set(false) }
        }
        val data = try {
            task.get(timeoutMs, TimeUnit.MILLISECONDS)
        } finally {
            if (task.cancel(true)) {
                // Some Process implementations close stdout synchronously.
                // Never wait for the pipe lock on the monitor handler.
                process.get()?.let { child ->
                    thread(name = "SonyLE-stop", isDaemon = true) {
                        runCatching { child.inputStream.close() }
                        runCatching { child.destroyForcibly() }
                    }
                }
            }
        }
        if (SystemClock.elapsedRealtime() - started >= timeoutMs) throw TimeoutException()
        return data.reader().use(parse)
    }
}
