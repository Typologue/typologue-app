$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$speaker = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    if ($env:TYPOLOGUE_SPEECH_MODE -eq 'voices') {
        $voices = @($speaker.GetInstalledVoices() | Where-Object { $_.Enabled } | ForEach-Object {
            @{ name = $_.VoiceInfo.Name; locale = $_.VoiceInfo.Culture.Name }
        })
        $catalog = ConvertTo-Json -InputObject $voices -Compress
        [IO.File]::WriteAllText($env:TYPOLOGUE_SPEECH_OUTPUT, $catalog)
    } elseif ($env:TYPOLOGUE_SPEECH_MODE -eq 'render') {
        $speaker.SelectVoice($env:TYPOLOGUE_SPEECH_NAME)
        if ($speaker.Voice.Name -ne $env:TYPOLOGUE_SPEECH_NAME -or
            $speaker.Voice.Culture.Name -ne $env:TYPOLOGUE_SPEECH_LOCALE) {
            throw 'Installed speech voice changed'
        }
        $format = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(
            22050,
            [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
            [System.Speech.AudioFormat.AudioChannel]::Mono
        )
        $speaker.SetOutputToWaveFile($env:TYPOLOGUE_SPEECH_OUTPUT, $format)
        $speaker.Speak([IO.File]::ReadAllText($env:TYPOLOGUE_SPEECH_INPUT))
        $speaker.SetOutputToNull()
    } else {
        throw 'Unknown system speech operation'
    }
} finally {
    $speaker.Dispose()
}
