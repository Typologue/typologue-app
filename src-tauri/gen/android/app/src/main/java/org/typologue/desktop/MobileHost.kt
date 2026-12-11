package org.typologue.desktop

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.AssetFileDescriptor
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.speech.tts.Voice
import android.system.Os
import android.system.OsConstants
import android.util.Base64
import android.util.Log
import androidx.activity.result.ActivityResult
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.util.UUID

@TauriPlugin
class MobileHost(private val activity: Activity) : Plugin(activity) {
    private val context = activity.applicationContext
    private val main = Handler(Looper.getMainLooper())
    private var speech: TextToSpeech? = null
    private var initialized = false
    private val supportedLanguages = setOf("en", "ja", "ko")
    private var voices = emptyMap<String, Voice>()
    private val catalogRequests = mutableListOf<Invoke>()
    private val initializationTimeout = Runnable { finishInitialization(false) }
    private var current: Utterance? = null
    private var pendingExport: StudyExport? = null
    private var pendingDocument: OpenDocument? = null

    @Command
    fun setStudyKeyboardCapture(invoke: Invoke) {
        val enabled = invoke.getArgs().getBoolean("enabled")
        (activity as MainActivity).studyKeyboardCapture = enabled
        invoke.resolve(JSObject().put("enabled", enabled))
    }

    private data class StudyExport(val invoke: Invoke, val source: File)
    private data class OpenDocument(
        val invoke: Invoke,
        val destination: File,
        val maxBytes: Long,
        val extensions: List<String>,
        val resourceArchive: Boolean,
    )

    private data class Utterance(
        val id: String,
        val invoke: Invoke,
        val output: File,
        val timeout: Runnable,
    )

    @Command
    fun fetchPublicArticle(invoke: Invoke) {
        Thread({
            try {
                val response = PublicArticleDownload.fetch(invoke.getArgs())
                invoke.resolve(JSObject().put("response", Base64.encodeToString(response, Base64.NO_WRAP)))
            } catch (error: Exception) {
                invoke.reject("Cannot retrieve the public HTTPS response", error)
            }
        }, "typologue-public-article").start()
    }

    @Command
    fun requestProvider(invoke: Invoke) {
        Thread({
            try {
                val response = PublicArticleDownload.provider(invoke.getArgs())
                invoke.resolve(JSObject().put("response", Base64.encodeToString(response, Base64.NO_WRAP)))
            } catch (_: Exception) {
                invoke.reject("Provider connection failed")
            }
        }, "typologue-provider").start()
    }

    @Command
    fun chooseStudyBackup(invoke: Invoke) {
        chooseDocument(invoke, resourceArchive = false)
    }

    @Command
    fun chooseResource(invoke: Invoke) {
        chooseDocument(invoke, resourceArchive = true)
    }

    private fun chooseDocument(invoke: Invoke, resourceArchive: Boolean) {
        val args = invoke.getArgs()
        val path = args.getString("path")
        val maxBytes = args.getLong("maxBytes")
        main.post {
            if (pendingDocument != null || pendingExport != null) {
                invoke.reject("A document picker is already open")
                return@post
            }
            try {
                val destination = File(path).canonicalFile
                val cache = context.cacheDir.canonicalFile
                val directory = checkNotNull(destination.parentFile)
                val extensions = if (resourceArchive) {
                    require(directory == cache && destination.name == "typologue-resource-import.archive" &&
                        maxBytes in 1..(8L * 1024 * 1024 * 1024))
                    buildList {
                        if (args.getBoolean("packs")) add(".typopack")
                        if (args.getBoolean("translationModels")) {
                            add(".tar")
                            add(".gguf")
                        }
                    }.also { require(it.isNotEmpty()) }
                } else {
                    require(directory.parentFile == cache && directory.name.startsWith("typologue-backup-") &&
                        destination.name == "Typologue-backup.zip" && maxBytes in 1..(64L * 1024 * 1024))
                    listOf(".zip")
                }
                val picker = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                    if (!resourceArchive) {
                        putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("application/zip", "application/x-zip-compressed"))
                    } else {
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
                    }
                    putExtra(Intent.EXTRA_LOCAL_ONLY, true)
                }
                pendingDocument = OpenDocument(invoke, destination, maxBytes, extensions, resourceArchive)
                startActivityForResult(invoke, picker, "completeDocument")
            } catch (error: Exception) {
                pendingDocument = null
                invoke.reject("Cannot open the document picker", error)
            }
        }
    }

    @ActivityCallback
    fun completeDocument(invoke: Invoke, result: ActivityResult) {
        val selection = pendingDocument?.takeIf { it.invoke === invoke } ?: return
        pendingDocument = null
        if (result.resultCode == Activity.RESULT_CANCELED) {
            invoke.resolve(JSObject())
            return
        }
        val document = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || document?.scheme != "content") {
            invoke.reject("The picker did not return a document")
            return
        }
        Thread({
            val resolver = context.contentResolver
            val reply = try {
                val name = resolver.query(document, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                    ?.use { if (it.moveToFirst()) it.getString(0) else null }
                    ?: throw IOException("Cannot read the selected document name")
                if (selection.extensions.none { name.endsWith(it, ignoreCase = true) }) {
                    throw IOException("The selected document has the wrong extension")
                }
                val selected = JSObject().put("filename", name)
                val asset = resolver.openAssetFileDescriptor(document, "r")
                    ?: throw IOException("Cannot open the selected document")
                asset.use {
                    val grant = result.data?.flags ?: 0
                    val stamp = if (selection.resourceArchive &&
                        grant and Intent.FLAG_GRANT_WRITE_URI_PERMISSION != 0 && canDeleteDocument(document)
                    ) fileStamp(asset) else null
                    asset.createInputStream().use { input ->
                        copyDocument(input, selection)
                        if (stamp != null && stamp == fileStamp(asset)) {
                            selected.put("original", JSObject().put("uri", document.toString()).put("stamp", stamp))
                        }
                    }
                }
                selected
            } catch (error: Exception) {
                invoke.reject("Cannot read the selected document", error)
                return@Thread
            }
            invoke.resolve(reply)
        }, "typologue-document-open").start()
    }

    private fun copyDocument(input: InputStream, selection: OpenDocument) {
        if (!selection.destination.createNewFile()) throw IOException("Document staging file already exists")
        selection.destination.outputStream().use { output ->
            val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
            var remaining = selection.maxBytes
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                if (count > remaining) throw IOException("Document exceeds size limit")
                output.write(buffer, 0, count)
                remaining -= count
            }
        }
    }

    private fun canDeleteDocument(document: Uri): Boolean = try {
        DocumentsContract.isDocumentUri(context, document) &&
            context.checkUriPermission(document, Process.myPid(), Process.myUid(), Intent.FLAG_GRANT_WRITE_URI_PERMISSION) ==
            PackageManager.PERMISSION_GRANTED &&
            context.contentResolver.query(document, arrayOf(DocumentsContract.Document.COLUMN_FLAGS), null, null, null)
                ?.use { it.moveToFirst() && it.getInt(0) and DocumentsContract.Document.FLAG_SUPPORTS_DELETE != 0 } == true
    } catch (error: Exception) {
        Log.w("Typologue", "Cannot check original document permissions", error)
        false
    }

    private fun fileStamp(asset: AssetFileDescriptor): String? = try {
        val stat = Os.fstat(asset.fileDescriptor)
        if (asset.startOffset != 0L || !OsConstants.S_ISREG(stat.st_mode) ||
            (asset.declaredLength != AssetFileDescriptor.UNKNOWN_LENGTH && asset.declaredLength != stat.st_size)
        ) null else listOf(
            stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtim.tv_sec, stat.st_mtim.tv_nsec,
            stat.st_ctim.tv_sec, stat.st_ctim.tv_nsec,
        ).joinToString(":")
    } catch (error: Exception) {
        Log.w("Typologue", "Cannot identify the original document", error)
        null
    }

    @Command
    fun deleteResourceOriginal(invoke: Invoke) {
        val args = invoke.getArgs()
        val document = Uri.parse(args.getString("uri"))
        val stamp = args.getString("stamp")
        Thread({
            val resolver = context.contentResolver
            var requested = false
            val outcome = try {
                if (canDeleteDocument(document)) {
                    resolver.openAssetFileDescriptor(document, "r")?.use { asset ->
                        if (fileStamp(asset) == stamp) {
                            requested = true
                            if (DocumentsContract.deleteDocument(resolver, document)) "deleted" else "retained"
                        } else "retained"
                    } ?: "retained"
                } else "retained"
            } catch (denied: SecurityException) {
                Log.w("Typologue", "Original document cleanup was denied", denied)
                "retained"
            } catch (error: Exception) {
                Log.w("Typologue", "Original document cleanup could not be confirmed", error)
                if (requested) "unconfirmed" else "retained"
            }
            invoke.resolve(JSObject().put("outcome", outcome))
        }, "typologue-document-delete").start()
    }

    @Command
    fun saveStudyExport(invoke: Invoke) {
        val path = invoke.getArgs().getString("path")
        main.post {
            if (pendingExport != null || pendingDocument != null) {
                invoke.reject("A document picker is already open")
                return@post
            }
            try {
                val source = File(path).canonicalFile
                val directory = checkNotNull(source.parentFile)
                require(directory.parentFile == context.cacheDir.canonicalFile &&
                    directory.name.startsWith("typologue-backup-") && source.isFile)
                val mime = when (source.name) {
                    "Typologue-backup.zip" -> "application/zip"
                    "Typologue-mistakes.csv" -> "text/csv"
                    else -> throw IOException("Unsupported study export format")
                }
                val picker = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = mime
                    putExtra(Intent.EXTRA_TITLE, source.name)
                    putExtra(Intent.EXTRA_LOCAL_ONLY, true)
                }
                pendingExport = StudyExport(invoke, source)
                startActivityForResult(invoke, picker, "completeStudyExport")
            } catch (error: Exception) {
                pendingExport = null
                invoke.reject("Cannot open the study export picker", error)
            }
        }
    }

    @ActivityCallback
    fun completeStudyExport(invoke: Invoke, result: ActivityResult) {
        val export = pendingExport?.takeIf { it.invoke === invoke } ?: return
        pendingExport = null
        if (result.resultCode == Activity.RESULT_CANCELED) {
            invoke.resolve(JSObject().put("saved", false))
            return
        }
        val destination = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || destination?.scheme != "content") {
            invoke.reject("The study export picker did not return a document")
            return
        }
        Thread({
            val resolver = context.contentResolver
            try {
                export.source.inputStream().use { input ->
                    val output = resolver.openOutputStream(destination, "wt")
                        ?: throw IOException("Cannot open the selected export document")
                    output.use { input.copyTo(it) }
                }
            } catch (error: Exception) {
                // ACTION_CREATE_DOCUMENT returns a newly created document.
                try {
                    if (!DocumentsContract.deleteDocument(resolver, destination)) {
                        Log.w("Typologue", "The document provider did not remove the failed export")
                    }
                } catch (cleanup: Exception) {
                    Log.w("Typologue", "Cannot remove the failed export document", cleanup)
                }
                invoke.reject("Cannot write the study export document", error)
                return@Thread
            }
            invoke.resolve(JSObject().put("saved", true))
        }, "typologue-study-export").start()
    }

    @Command
    fun preparePack(invoke: Invoke) {
        val repair = invoke.getArgs().optBoolean("repair")
        Thread({
            try {
                val pack = StarterPack.prepare(context, repair)
                val reply = JSObject()
                if (pack != null) reply.put("path", pack.absolutePath)
                invoke.resolve(reply)
            } catch (error: Exception) {
                invoke.reject("Cannot prepare the packaged starter pack", error)
            }
        }, "typologue-starter-pack").start()
    }

    @Command
    fun speechCatalog(invoke: Invoke) {
        main.post {
            if (initialized) {
                resolveCatalog(invoke)
            } else {
                catalogRequests.add(invoke)
                if (speech == null) {
                    try {
                        speech = TextToSpeech(context) { status ->
                            main.post { finishInitialization(status == TextToSpeech.SUCCESS) }
                        }
                        main.postDelayed(initializationTimeout, 5000)
                    } catch (_: RuntimeException) {
                        finishInitialization(false)
                    }
                }
            }
        }
    }

    private fun finishInitialization(success: Boolean) {
        if (initialized) return
        initialized = true
        main.removeCallbacks(initializationTimeout)
        if (success) {
            try {
                val engine = checkNotNull(speech)
                if (engine.setOnUtteranceProgressListener(listener) == TextToSpeech.SUCCESS) {
                    voices = engine.voices.orEmpty()
                        .filter { it.locale.language in supportedLanguages && isInstalledOffline(it) }
                        .sortedWith(compareByDescending<Voice> { it.quality }.thenBy { it.name })
                        .groupBy { it.locale.language }
                        .mapValues { (_, candidates) -> candidates.first() }
                }
            } catch (_: RuntimeException) {
                voices = emptyMap()
            }
        }
        if (voices.isEmpty()) {
            speech?.shutdown()
            speech = null
        }
        catalogRequests.forEach(::resolveCatalog)
        catalogRequests.clear()
    }

    private fun resolveCatalog(invoke: Invoke) {
        invoke.resolve(JSObject().put("languages", JSONArray(voices.keys.sorted())))
    }

    private fun isInstalledOffline(voice: Voice): Boolean =
        !voice.isNetworkConnectionRequired &&
            TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED !in voice.features.orEmpty()

    @Command
    fun renderSpeech(invoke: Invoke) {
        val args = invoke.getArgs()
        val language = args.getString("language")
        val text = args.getString("text")
        if (text.isBlank() || '\u0000' in text || text.toByteArray(Charsets.UTF_8).size > 1024) {
            invoke.reject("Invalid system speech text")
            return
        }
        main.post { beginUtterance(invoke, language, text) }
    }

    private fun beginUtterance(invoke: Invoke, language: String, text: String) {
        val engine = speech
        val voice = voices[language]
        if (engine == null || voice == null) {
            invoke.reject("No installed offline voice for this language")
            return
        }
        if (current != null) {
            invoke.reject("System speech is already running", "busy")
            return
        }
        val output = try {
            File.createTempFile("typologue-speech-", ".wav", context.cacheDir)
        } catch (error: IOException) {
            invoke.reject("Cannot create the system speech file", error)
            return
        }
        val id = UUID.randomUUID().toString()
        val timeout = Runnable {
            finishUtterance(id, "System speech timed out")
            engine.stop()
        }
        current = Utterance(id, invoke, output, timeout)
        try {
            val selected = if (engine.setVoice(voice) == TextToSpeech.SUCCESS) engine.voice else null
            if (selected == null || selected.name != voice.name || selected.locale.language != language ||
                !isInstalledOffline(selected) || engine.synthesizeToFile(text, Bundle(), output, id) != TextToSpeech.SUCCESS) {
                finishUtterance(id, "System speech could not start")
                return
            }
            main.postDelayed(timeout, 12000)
        } catch (_: RuntimeException) {
            finishUtterance(id, "System speech could not start")
        }
    }

    private val listener = object : UtteranceProgressListener() {
        override fun onStart(utteranceId: String) {}

        override fun onDone(utteranceId: String) {
            main.post { finishUtterance(utteranceId, null) }
        }

        @Deprecated("Required by UtteranceProgressListener")
        override fun onError(utteranceId: String) {
            main.post { finishUtterance(utteranceId, "System speech failed") }
        }

        override fun onError(utteranceId: String, errorCode: Int) {
            main.post { finishUtterance(utteranceId, "System speech failed ($errorCode)") }
        }
    }

    private fun finishUtterance(id: String, error: String?) {
        val utterance = current?.takeIf { it.id == id } ?: return
        current = null
        main.removeCallbacks(utterance.timeout)
        if (error != null) {
            utterance.output.delete()
            utterance.invoke.reject(error)
        } else {
            Thread({
                try {
                    if (utterance.output.length() !in 45L..(4L * 1024 * 1024)) {
                        throw IOException("Invalid system speech output length")
                    }
                    val bytes = utterance.output.readBytes()
                    utterance.invoke.resolve(
                        JSObject().put("audio", Base64.encodeToString(bytes, Base64.NO_WRAP))
                    )
                } catch (error: IOException) {
                    utterance.invoke.reject("Cannot read the system speech file", error)
                } finally {
                    utterance.output.delete()
                }
            }, "typologue-speech-result").start()
        }
    }

    override fun onStop() {
        main.post {
            current?.let { finishUtterance(it.id, "System speech stopped") }
            speech?.stop()
        }
    }

    override fun onDestroy(activity: AppCompatActivity) {
        main.post {
            pendingExport?.invoke?.resolve(JSObject().put("saved", false))
            pendingExport = null
            pendingDocument?.invoke?.resolve(JSObject())
            pendingDocument = null
            finishInitialization(false)
            current?.let { finishUtterance(it.id, "System speech stopped") }
            speech?.shutdown()
            speech = null
            voices = emptyMap()
        }
    }
}
