"""Speaks video/script.json with Kokoro (Apache-2.0), on the runner itself: one WAV for each line."""
import json, os, soundfile
from kokoro_onnx import Kokoro

voice = Kokoro("kokoro-v1.0.onnx", "voices-v1.0.bin")
os.makedirs("spoken", exist_ok=True)
for line in json.load(open("video/script.json", encoding="utf-8")):
    samples, rate = voice.create(line.get("say", line["text"]), voice="am_michael", speed=1.0, lang="en-us")
    soundfile.write(f"spoken/{line['id']}.wav", samples, rate)
    print(line["id"], round(len(samples) / rate, 2))
