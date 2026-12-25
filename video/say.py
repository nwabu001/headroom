"""Speaks video/script.json with Kokoro (Apache-2.0), on the runner itself: one WAV for each line."""
import json, os, re, soundfile
from kokoro_onnx import Kokoro

voice = Kokoro("kokoro-v1.0.onnx", "voices-v1.0.bin")
os.makedirs("spoken", exist_ok=True)
for line in json.load(open("video/script.json", encoding="utf-8")):
    sounds = voice.tokenizer.phonemize(line["text"], "en-us")
    # The name as in "virtual" and "tax", both syllables clear: left alone it comes out as "vertex".
    named, times = re.subn(r"v[^\s]*ks", "vˈɜːɹtˌæks", sounds)
    assert times == line["text"].count("virtax"), sounds
    if times: print(sounds, "->", named)
    samples, rate = voice.create(named, voice="am_michael", speed=1.0, lang="en-us", is_phonemes=True)
    soundfile.write(f"spoken/{line['id']}.wav", samples, rate)
    print(line["id"], round(len(samples) / rate, 2))
