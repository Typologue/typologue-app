package org.typologue.desktop

import android.content.Context
import android.util.Base64
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.security.MessageDigest

internal object StarterPack {
    @Synchronized
    fun prepare(context: Context, repair: Boolean): File? {
        val manifest = try {
            context.assets.open("pack/manifest.json").use { it.readBytes() }
        } catch (_: FileNotFoundException) {
            return null
        }
        val root = File(context.noBackupFilesDir, "starter-packs")
        check(root.isDirectory || root.mkdirs()) { "Cannot create the starter pack directory" }
        root.listFiles()?.filter { it.name.startsWith(".stage-") }?.forEach(::removeTree)
        val identity = Base64.encodeToString(
            MessageDigest.getInstance("SHA-256").digest(manifest),
            Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP
        )
        val installed = File(root, identity)
        val cachedManifest = File(installed, "manifest.json")
        if (!repair && cachedManifest.isFile && cachedManifest.readBytes().contentEquals(manifest)) {
            return installed
        }

        val staging = Files.createTempDirectory(root.toPath(), ".stage-").toFile()
        try {
            val files = JSONObject(manifest.toString(Charsets.UTF_8)).getJSONArray("files")
            for (index in 0 until files.length()) {
                val item = files.getJSONObject(index)
                val path = item.getString("path")
                require(safePath(path) && path != "manifest.json") { "Invalid starter pack path" }
                val output = File(staging, path)
                val parent = checkNotNull(output.parentFile)
                check(parent.isDirectory || parent.mkdirs())
                check(output.createNewFile()) { "Duplicate starter pack path" }
                context.assets.open("pack/$path").use { input ->
                    val expected = item.getLong("bytes")
                    val digest = MessageDigest.getInstance("SHA-256")
                    var total = 0L
                    output.outputStream().use { stream ->
                        val buffer = ByteArray(64 * 1024)
                        while (true) {
                            val count = input.read(buffer)
                            if (count == -1) break
                            total += count
                            check(total <= expected) { "Starter pack file length differs from its manifest" }
                            digest.update(buffer, 0, count)
                            stream.write(buffer, 0, count)
                        }
                        stream.fd.sync()
                    }
                    val hash = digest.digest().joinToString("") { "%02x".format(it.toInt() and 0xff) }
                    check(total == expected && hash == item.getString("sha256")) {
                        "Starter pack file does not match its manifest"
                    }
                }
            }
            File(staging, "manifest.json").outputStream().use { stream ->
                stream.write(manifest)
                stream.fd.sync()
            }
            if (installed.exists()) removeTree(installed)
            Files.move(staging.toPath(), installed.toPath(), ATOMIC_MOVE)
            return installed
        } finally {
            if (staging.exists()) removeTree(staging)
        }
    }

    private fun safePath(path: String): Boolean =
        '\\' !in path && '\u0000' !in path &&
            path.split('/').all { it.isNotEmpty() && it != "." && it != ".." }

    private fun removeTree(directory: File) {
        Files.walk(directory.toPath()).use { paths ->
            paths.sorted(Comparator.reverseOrder()).forEach { Files.delete(it) }
        }
    }
}
