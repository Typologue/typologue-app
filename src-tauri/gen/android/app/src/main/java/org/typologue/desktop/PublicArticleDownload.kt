package org.typologue.desktop

import android.util.Base64
import android.net.InetAddresses
import android.os.SystemClock
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

internal object PublicArticleDownload {
    private const val HTTPS_PORT = 443
    private const val MAX_RESPONSE_BYTES = 2 * 1024 * 1024 + 128 * 1024
    private val timeouts = ScheduledThreadPoolExecutor(1).apply { removeOnCancelPolicy = true }

    fun fetch(args: JSONObject): ByteArray {
        val host = args.getString("host")
        val target = args.getString("target")
        val userAgent = args.getString("userAgent")
        val maxBytes = args.getInt("maxBytes")
        val timeout = args.getLong("timeoutMs")
        val addresses = args.getJSONArray("addresses")
        require(host.length in 1..253 && host.all { it in '!'..'~' })
        require(target.startsWith('/') && target.length <= 3 * 4096 && target.all { it in '!'..'~' })
        require(userAgent.length in 1..64 && userAgent.all { it in '!'..'~' })
        require(maxBytes in 1..MAX_RESPONSE_BYTES && timeout in 1..18_000 && addresses.length() in 1..8)

        val request = ("GET $target HTTP/1.1\r\nHost: $host\r\nUser-Agent: $userAgent\r\n" +
            "Accept-Encoding: identity\r\nConnection: close\r\n\r\n").toByteArray(Charsets.US_ASCII)
        return transfer(host, HTTPS_PORT, true, request, addresses, timeout, maxBytes)
    }

    fun provider(args: JSONObject): ByteArray {
        val host = args.getString("host")
        val port = args.getInt("port")
        val secure = args.getBoolean("secure")
        val timeout = args.getLong("timeoutMs")
        val maxBytes = args.getInt("maxBytes")
        val addresses = args.getJSONArray("addresses")
        val request = Base64.decode(args.getString("request"), Base64.NO_WRAP)
        require(request.size <= 320 * 1024 && port in 1..65535 && timeout in 1..120_000)
        require(maxBytes in 1..MAX_RESPONSE_BYTES && addresses.length() == 1)
        require(secure || (host in setOf("127.0.0.1", "localhost", "[::1]") &&
            InetAddresses.parseNumericAddress(addresses.getString(0)).isLoopbackAddress))
        return transfer(host, port, secure, request, addresses, timeout, maxBytes)
    }

    private fun transfer(host: String, port: Int, secure: Boolean, request: ByteArray,
                         addresses: org.json.JSONArray, timeout: Long, maxBytes: Int): ByteArray {
        val deadline = SystemClock.elapsedRealtime() + timeout
        val tlsHost = host.removeSurrounding("[", "]")
        val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
        var failure: IOException? = null
        for (index in 0 until addresses.length()) {
            val address = InetAddresses.parseNumericAddress(addresses.getString(index))
            val remaining = deadline - SystemClock.elapsedRealtime()
            if (remaining <= 0) throw SocketTimeoutException("Public HTTPS request timed out")
            Socket(Proxy.NO_PROXY).use { socket ->
                val cancel = timeouts.schedule({ socket.close() }, remaining, TimeUnit.MILLISECONDS)
                try {
                    socket.connect(InetSocketAddress(address, port), minOf(remaining, 5000).toInt())
                    socket.soTimeout = remaining.toInt()
                    if (!secure) {
                        socket.outputStream.write(request)
                        socket.outputStream.flush()
                        return readResponse(socket, maxBytes)
                    }
                    // The resolved address controls routing. The original host controls SNI and the certificate check.
                    (factory.createSocket(socket, tlsHost, port, true) as SSLSocket).use { tls ->
                        tls.sslParameters = tls.sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
                        tls.startHandshake()
                        tls.outputStream.write(request)
                        tls.outputStream.flush()
                        return readResponse(tls, maxBytes)
                    }
                } catch (error: IOException) {
                    failure = error
                } finally {
                    cancel.cancel(false)
                }
            }
        }
        throw IOException("Public HTTPS request failed", failure)
    }

    private fun readResponse(socket: Socket, maxBytes: Int): ByteArray {
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(8192)
        val input = socket.inputStream
        while (true) {
            val read = input.read(buffer, 0, minOf(buffer.size, maxBytes - output.size() + 1))
            if (read < 0) return output.toByteArray()
            if (read > maxBytes - output.size()) throw IOException("Public response exceeded its read limit")
            output.write(buffer, 0, read)
        }
    }
}
