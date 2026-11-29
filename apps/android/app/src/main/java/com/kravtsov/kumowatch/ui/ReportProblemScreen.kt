package com.kravtsov.kumowatch.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import com.kravtsov.kumowatch.Diagnostics
import com.kravtsov.kumowatch.IssueReport
import uniffi.kumo_ffi.RelayClient
import uniffi.kumo_ffi.RelayException
import android.content.ActivityNotFoundException
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Long pastes would overflow the saved-state Bundle; GitHub's link holds far less anyway. */
private const val MAX_DRAFT_CHARS = 20_000

/** The log, or why there is none and whether trying again could help. */
private sealed interface LogResult {
    data class Got(val diagnostics: Diagnostics) : LogResult
    data class Missing(val reason: String, val retry: Boolean) : LogResult
}

/**
 * Through the app's relay client: the pairing it uses now, 8 s for the whole call, and the request
 * is cancelled when this coroutine is (the form closed), even before it started.
 */
private suspend fun fetchDiagnostics(relay: RelayClient): LogResult = try {
    val d = relay.diagnostics()
    LogResult.Got(Diagnostics(d.version, d.os, d.log))
} catch (e: RelayException.Unauthorized) {
    LogResult.Missing("The computer no longer accepts this phone's pairing. Pair it again.", retry = false)
} catch (e: RelayException.Rejected) {
    LogResult.Missing(e.message ?: "The computer refused to send its log.", retry = false)
} catch (e: RelayException.NotPaired) {
    LogResult.Missing("Pair a computer to include its log.", retry = false)
} catch (e: RelayException) {
    LogResult.Missing("Couldn't reach the computer. It may be asleep or offline.", retry = true)
}

/** A new file for each share: an app still holding an earlier grant never sees a later log. */
private fun logFile(context: Context, log: String): java.io.File {
    val dir = java.io.File(context.cacheDir, "logs").apply { mkdirs() }
    val dayAgo = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
    dir.listFiles()?.filter { it.lastModified() < dayAgo }?.forEach { it.delete() }
    return java.io.File.createTempFile("better-kumo-log-", ".txt", dir).apply { writeText(log + "\n") }
}

private fun phoneDescription(context: Context): String {
    val info = context.packageManager.getPackageInfo(context.packageName, 0)
    @Suppress("DEPRECATION")
    val code = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()
    return "Better Kumo Android ${info.versionName} ($code), ${Build.MANUFACTURER} ${Build.MODEL}, Android ${Build.VERSION.RELEASE}"
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReportProblemScreen(relay: RelayClient, pairing: Int, onDone: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // Read again when the phone pairs with another computer (or the same one anew) meanwhile.
    val paired = remember(pairing) { relay.isPaired() }
    var error by remember { mutableStateOf<String?>(null) }
    var opened by rememberSaveable { mutableStateOf(false) }
    var title by rememberSaveable { mutableStateOf("") }
    var description by rememberSaveable { mutableStateOf("") }
    // Off until the person has seen this log and chosen to send it. Not saveable: after the activity
    // is recreated the log is fetched again and may differ, so it must be chosen again.
    var includeLog by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(paired) }
    var result by remember { mutableStateOf<LogResult?>(null) }
    var attempt by remember { mutableStateOf(0) }
    // A new pairing cancels a fetch for the old one (its result is never stored) and drops the
    // old computer's log and the choice to send it before anything else can use them.
    LaunchedEffect(attempt, pairing) {
        includeLog = false
        result = null
        if (paired) {
            loading = true
            result = fetchDiagnostics(relay)
        }
        loading = false
    }
    val diagnostics = (result as? LogResult.Got)?.diagnostics
    // The text the Save picker was opened for, so a newer fetch cannot change what gets saved.
    var saving by remember { mutableStateOf<String?>(null) }
    val save = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.CreateDocument("text/plain"),
    ) { uri ->
        val text = saving ?: return@rememberLauncherForActivityResult
        saving = null
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            error = runCatching {
                withContext(Dispatchers.IO) {
                    val output = context.contentResolver.openOutputStream(uri)
                        ?: throw java.io.IOException("the selected document couldn't be opened")
                    output.use { it.write((text + "\n").toByteArray()) }
                }
            }.exceptionOrNull()?.let { "Couldn't save the log: ${it.message ?: it.javaClass.simpleName}" }
        }
    }
    val log = diagnostics?.log?.takeIf { it.isNotBlank() }
    BackHandler(onBack = onDone)

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Report a problem") },
                navigationIcon = { IconButton(onClick = onDone) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding().verticalScroll(rememberScrollState())) {
            Text(
                "Describe the problem here. GitHub opens with it filled in: add screenshots there and tap Submit. " +
                    "GitHub receives the draft as soon as it opens, before you tap Submit.",
                Modifier.padding(16.dp),
            )
            OutlinedTextField(
                value = title,
                onValueChange = { title = it.take(MAX_DRAFT_CHARS) },
                label = { Text("Title") },
                placeholder = { Text("Short summary") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            )
            OutlinedTextField(
                value = description,
                onValueChange = { description = it.take(MAX_DRAFT_CHARS) },
                label = { Text("What happened") },
                placeholder = { Text("What did you do, what did you expect, what happened instead?") },
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                // Bounded: inside the page's scroll, a tall paste scrolls within the field.
                maxLines = 12,
                modifier = Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 320.dp).padding(16.dp),
            )
            ListItem(
                headlineContent = { Text("Include the computer's log") },
                supportingContent = {
                    val missing = result as? LogResult.Missing
                    Text(
                        when {
                            !paired -> "Pair a computer to include its log."
                            loading -> "Getting the log…"
                            missing != null -> missing.reason
                            log == null -> "The computer's log is empty."
                            else -> "Its recent lines, with the names, ids and paths Better Kumo recognizes " +
                                "removed. Read it below first: anything left in it goes to GitHub."
                        },
                    )
                },
                trailingContent = {
                    Switch(
                        checked = log != null && includeLog,
                        enabled = log != null,
                        onCheckedChange = { includeLog = it },
                    )
                },
            )
            if (log != null) {
                // Exactly what goes into the issue and the file, readable before it is switched on.
                androidx.compose.material3.Surface(
                    color = androidx.compose.material3.MaterialTheme.colorScheme.surfaceVariant,
                    shape = androidx.compose.material3.MaterialTheme.shapes.small,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) {
                    Text(
                        log,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                        style = androidx.compose.material3.MaterialTheme.typography.bodySmall,
                        modifier = Modifier.heightIn(max = 240.dp).verticalScroll(rememberScrollState()).padding(8.dp),
                    )
                }
            }
            // Everything else the issue gets, shown before it opens.
            val phone = remember { phoneDescription(context) }
            @Suppress("DEPRECATION")
            val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
            val computer = when {
                !paired -> "not paired"
                diagnostics == null -> "log not available"
                else -> "Better Kumo ${diagnostics.version} on ${diagnostics.os}"
            }
            Text(
                "The issue also gets these lines:\nPhone: $phone\nComputer: $computer",
                style = androidx.compose.material3.MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
            val link = IssueReport.link(title, description, phone, computer, log?.takeIf { includeLog })
            // What the link leaves out, said before it opens.
            if (link.cut) {
                Text(
                    "Your description is too long for the link, so its end will be cut. Copy it first and paste the rest on GitHub.",
                    color = androidx.compose.material3.MaterialTheme.colorScheme.error,
                    style = androidx.compose.material3.MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                )
                TextButton(
                    onClick = { clipboard.setText(androidx.compose.ui.text.AnnotatedString(description)) },
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) { Text("Copy the description") }
            }
            if (link.logTotal > link.logLines) {
                Text(
                    if (link.logLines == 0) {
                        "The log doesn't fit in the link. Share or save the log file below and attach it on GitHub."
                    } else {
                        "The link carries the newest ${link.logLines} of ${link.logTotal} log lines. " +
                            "Share or save the log file below to give GitHub all of it."
                    },
                    style = androidx.compose.material3.MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                )
            }
            Button(
                enabled = title.isNotBlank() || description.isNotBlank(),
                onClick = {
                    val url = link.url
                    // The form stays: GitHub may ask to sign in, and the log file is shared from here.
                    try {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                        error = null
                        opened = true
                    } catch (e: ActivityNotFoundException) {
                        error = "No browser can open GitHub. Install or enable one, then try again."
                    }
                },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            ) { Text("Open GitHub") }
            if (log != null && includeLog) {
                TextButton(
                    onClick = {
                        scope.launch {
                            error = null
                            try {
                                val file = withContext(Dispatchers.IO) { logFile(context, log) }
                                val uri = androidx.core.content.FileProvider.getUriForFile(
                                    context, "${context.packageName}.logs", file,
                                )
                                val send = Intent(Intent.ACTION_SEND)
                                    .setType("text/plain")
                                    .putExtra(Intent.EXTRA_STREAM, uri)
                                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                context.startActivity(Intent.createChooser(send, "Share the log"))
                            } catch (e: Exception) {
                                error = "Couldn't share the log: ${e.message ?: e.javaClass.simpleName}"
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) { Text("Share the log file…") }
                // Somewhere GitHub's upload picker can reach, such as Downloads.
                TextButton(
                    onClick = {
                        saving = log
                        save.launch("better-kumo-log.txt")
                    },
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) { Text("Save the log file…") }
            } else if ((result as? LogResult.Missing)?.retry == true && !loading) {
                TextButton(
                    onClick = { attempt++ },
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) { Text("Try again to get the log") }
            }
            if (opened) {
                Text(
                    "GitHub opened with your report. Attach screenshots and the log file there, then tap Submit. " +
                        "Your text stays here until you go back.",
                    Modifier.padding(16.dp),
                )
            }
            error?.let {
                Text(it, color = androidx.compose.material3.MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
            }
        }
    }
}
