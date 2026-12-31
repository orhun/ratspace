"""Read 16 kHz mono PCM and emit a full, revisable line per recognition update."""
import json
import sys
import vosk

vosk.SetLogLevel(-1)
recognizer = vosk.KaldiRecognizer(vosk.Model(sys.argv[1]), 16000)
confirmed = []
previous = ""
while chunk := sys.stdin.buffer.read(1600):
    if recognizer.AcceptWaveform(chunk):
        confirmed.append(json.loads(recognizer.Result())["text"])
        partial = ""
    else:
        partial = json.loads(recognizer.PartialResult())["partial"]
    current = " ".join([*confirmed, partial]).strip()
    if current != previous:
        print(current)
        previous = current

confirmed.append(json.loads(recognizer.FinalResult())["text"])
print(" ".join(confirmed).strip())
