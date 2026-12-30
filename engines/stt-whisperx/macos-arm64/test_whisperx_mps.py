"""Mac WhisperX contracts using only test doubles and short synthetic PCM."""

import contextlib
import hashlib
import importlib.util
import json
import os
import sys
import tempfile
import threading
import unittest
import wave
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import av
import numpy as np

import whisperx_mps as wx


HERE = Path(__file__).resolve().parent


def adapter(backend):
    spec = importlib.util.spec_from_file_location("whisperx_engine", HERE.parent / "entrypoint.py")
    engine = importlib.util.module_from_spec(spec)
    with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND=backend), patch.dict(sys.modules, hinomo_ipc=Mock()):
        spec.loader.exec_module(engine)
    return engine


class MacWhisperXTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(sys, "path", sys.path.copy()))
        self.engine = adapter("apple_mps")
        self.temp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.temp / "models/stt-whisperx"
        self.enterContext(patch.dict(os.environ, HINOMO_DATA_DIR=str(self.temp), PYTORCH_ENABLE_MPS_FALLBACK="0"))
        self.fetch = self.enterContext(patch("urllib.request.urlopen", side_effect=AssertionError("unexpected network")))
        self.spec = {"source_media": __file__, "output_path": str(self.temp / "track.json"),
                     "params": {}, "private_mode": True}
        self.request = self.engine.parse_request(self.spec)
        self.failure = self.engine.EngineFailure
        self.session = Mock(cancelled=threading.Event())
        self.audio = np.zeros(16000, dtype=np.float32)
        self.torch = SimpleNamespace(device=str, backends=SimpleNamespace(mps=SimpleNamespace(is_available=lambda: True)),
                                     inference_mode=contextlib.nullcontext)
        self.types = Mock(return_value={"float16"})
        self.enterContext(patch.dict(sys.modules, torch=self.torch,
                                     ctranslate2=SimpleNamespace(get_supported_compute_types=self.types)))

    def fixtures(self):
        manifest = json.loads((HERE / "weights.json").read_text())
        self.assertEqual({name.split("/")[0] for name in manifest}, {"asr", "ja"})
        fake_manifest = {}
        for name, digest in manifest.items():
            self.assertRegex(digest, "^[a-f0-9]{64}$")
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            data = name.encode()
            path.write_bytes(data)
            fake_manifest[name] = hashlib.sha256(data).hexdigest()
        (self.temp / "weights.json").write_text(json.dumps(fake_manifest))
        self.enterContext(patch.object(wx, "__file__", str(self.temp / "whisperx_mps.py")))

    def run_adapter(self):
        return wx.transcribe(self.session, self.request, self.audio, self.failure)

    def test_only_supported_mac_options_reach_the_models(self):
        self.assertEqual(self.request["device"], "mps")
        for key, val in (("device", "cpu"), ("device", "cuda"), ("compute_type", "int8"),
                         ("diarize", True), ("language", "English"), ("vad_method", "pyannote"),
                         ("model_id", "other"), ("model_path", "external"), ("allow_download", 1)):
            with self.subTest(key=key), self.assertRaises(self.failure):
                self.engine.parse_request({**self.spec, "params": {key: val}})
        legacy = adapter("cuda")
        choices = dict(device="cpu", language="en", model_id="small", vad_method="pyannote")
        parsed = legacy.parse_request({**self.spec, "params": choices})
        self.assertEqual({k: parsed[k] for k in choices}, choices)

    def test_mps_language_codes_and_auto(self):
        for code in ("en", "KO", "zh", "de", "yue", "auto"):
            parsed = self.engine.parse_request({**self.spec, "params": {"language": code}})
            self.assertEqual(parsed["language"], code.lower())
        for code in ("../en", "e1", "ja,en", "auto!", "", None):
            with self.assertRaises(self.failure):
                self.engine.parse_request({**self.spec, "params": {"language": code}})

    def test_speech_windows_preserve_long_pauses_and_limit_context(self):
        regions = [SimpleNamespace(start=a, end=b) for a, b in (
            (0, 3.4), (16, 17), (17.2, 19.5), (33.5, 53), (53.1, 64),
        )]
        self.assertEqual(wx._speech_windows(regions, 30), [
            (0, 3.4), (16, 19.5), (33.5, 53), (53.1, 64),
        ])

    def test_native_timing_uses_speech_offsets_and_the_detected_language(self):
        self.fixtures()
        self.request.update(language="auto", clip_range={"start_ms": 4000, "end_ms": 4800})
        runtime = SimpleNamespace(device="mps", compute_type="float16")
        model = Mock(model=runtime, supported_languages=["ko", "ja"])
        pipeline = Mock(model=model)
        pipeline.detect_language.return_value = "ko"
        vad = Mock(chunk_size=0.5, return_value=[
            SimpleNamespace(start=0.10, end=0.40), SimpleNamespace(start=0.60, end=0.95),
        ])
        model.transcribe.return_value = ([SimpleNamespace(start=0.02, end=0.5, text=" 안녕하세요 ")], None)
        with patch.dict(sys.modules, whisperx=SimpleNamespace(load_model=Mock(return_value=pipeline))), \
                patch.object(wx, "make_vad", return_value=vad), patch.object(wx, "_align") as align:
            language, cues = self.run_adapter()
            self.assertEqual(language, "ko")
            self.assertEqual(cues, [
                {"start_ms": 120, "end_ms": 400, "text": "안녕하세요"},
                {"start_ms": 620, "end_ms": 800, "text": "안녕하세요"},
            ])
            align.assert_not_called()
            self.assertEqual([len(c.args[0]) for c in model.transcribe.call_args_list], [4800, 5600])
            self.assertTrue(all(c.kwargs["language"] == "ko" and c.kwargs["word_timestamps"]
                                for c in model.transcribe.call_args_list))
            self.request["language"] = "zz"
            with self.assertRaisesRegex(self.failure, "language code"):
                self.run_adapter()
            self.assertEqual(pipeline.detect_language.call_count, 1)
            self.fetch.assert_not_called()

    def test_native_timing_stops_on_cancellation_and_handles_silence(self):
        model, vad = Mock(), Mock(chunk_size=30, return_value=[])
        self.assertEqual(wx._timed_segments(self.session, model, vad, self.audio, "en"), [])
        model.transcribe.assert_not_called()
        vad.return_value = [SimpleNamespace(start=0.0, end=1.0)]
        self.session.cancelled.set()
        with self.assertRaises(wx._Cancelled):
            wx._timed_segments(self.session, model, vad, self.audio, "en")
        model.transcribe.assert_not_called()

    def test_private_and_offline_jobs_never_fetch(self):
        for private, allow, offline in ((True, True, "0"), (False, False, "0"), (False, True, "1")):
            self.request.update(private_mode=private, allow_download=allow)
            with patch.dict(os.environ, HINOMO_OFFLINE=offline), self.assertRaises(self.failure) as caught:
                self.run_adapter()
            self.assertEqual(caught.exception.code, "MODEL_MISSING")
            self.assertNotIn(str(self.temp), str(caught.exception))
        self.fetch.assert_not_called()

    def test_only_verified_model_files(self):
        self.fixtures()
        self.assertEqual(wx._prepare(self.session, self.request, self.failure), self.root)
        extra = self.root / "ja/adapter_config.json"
        extra.write_text("{}")
        with self.assertRaises(self.failure):
            wx._prepare(self.session, self.request, self.failure)
        extra.unlink()
        (self.root / "asr/model.bin").write_bytes(b"modified")
        with self.assertRaises(self.failure):
            wx._prepare(self.session, self.request, self.failure)
        self.fetch.assert_not_called()

    def test_finder_and_interrupted_download_files_are_preserved(self):
        self.fixtures()
        for name in ("ja/.DS_Store", "asr/tmpab_123cd.part"):
            path = self.root / name
            path.write_bytes(b"untouched")
            with self.subTest(name=name):
                self.assertEqual(wx._prepare(self.session, self.request, self.failure), self.root)
                self.assertEqual(path.read_bytes(), b"untouched")
        self.fetch.assert_not_called()

    def test_unrecognized_partial_files_and_non_regular_files_are_rejected(self):
        self.fixtures()
        for name in ("model.bin.part", "tmp1234567.part", "tmp12345678.part.json", ".DS_Store.json"):
            path = self.root / "ja" / name
            path.touch()
            with self.subTest(name=name), self.assertRaises(self.failure):
                wx._prepare(self.session, self.request, self.failure)
            path.unlink()
        for name in (".DS_Store", "tmp12345678.part"):
            path = self.root / "asr" / name
            path.symlink_to("model.bin")
            with self.subTest(link=name), self.assertRaises(self.failure):
                wx._prepare(self.session, self.request, self.failure)
            path.unlink()
            path.mkdir()
            with self.subTest(directory=name), self.assertRaises(self.failure):
                wx._prepare(self.session, self.request, self.failure)
            path.rmdir()

    def test_mps_must_be_available_before_preparing_weights(self):
        with patch.object(wx, "_prepare") as prepare:
            self.types.return_value = {"float32"}
            with self.assertRaises(self.failure):
                self.run_adapter()
            self.types.assert_called_once_with("mps")
            self.types.side_effect = ValueError("device")
            with self.assertRaises(self.failure):
                self.run_adapter()
            with patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK="1"), self.assertRaises(self.failure):
                self.run_adapter()
            prepare.assert_not_called()

    def test_silero_jit_requires_mps_input_and_output(self):
        cpu = SimpleNamespace(device=SimpleNamespace(type="cpu"))
        mps = SimpleNamespace(device=SimpleNamespace(type="mps"))
        model = Mock(return_value=mps)
        model.eval.return_value.to.return_value = model
        model.parameters.return_value, model.buffers.return_value = [mps], []
        load = Mock(return_value=model)
        with patch.dict(sys.modules, silero_vad=SimpleNamespace(load_silero_vad=load)):
            vad = wx._SileroModel("mps", self.failure)
            load.assert_called_once_with(onnx=False)
            model.eval.return_value.to.assert_called_once_with("mps")
            self.assertIs(vad(mps, 16000), mps)
            with self.assertRaises(self.failure):
                vad(cpu, 16000)
            model.return_value = cpu
            with self.assertRaises(self.failure):
                vad(mps, 16000)
            model.buffers.return_value = [cpu]
            with self.assertRaises(self.failure):
                wx._SileroModel("mps", self.failure)

    def test_ct2_device_and_alignment_are_mandatory(self):
        self.fixtures()
        runtime = SimpleNamespace(device="cpu", compute_type="float16")
        pipeline = Mock(model=SimpleNamespace(model=runtime, supported_languages=["ja"]))
        load = Mock(return_value=pipeline)
        vad = Mock()
        segments = [{"start": 0, "end": 1, "text": "テスト"}]
        pipeline.transcribe.return_value = {"segments": segments}
        with patch.dict(sys.modules, whisperx=SimpleNamespace(load_model=load)), \
                patch.object(wx, "make_vad", return_value=vad), patch.object(wx, "_align") as align:
            with self.assertRaises(self.failure):
                self.run_adapter()
            pipeline.transcribe.assert_not_called()
            runtime.device = "mps"
            align.return_value = [{"start": 0.1, "end": 0.85, "text": "テスト"}]
            self.request.update(clip_range=dict(start_ms=200, end_ms=950))
            self.assertEqual(self.run_adapter(), ("ja", [{"start_ms": 100, "end_ms": 750, "text": "テスト"}]))
            load.assert_called_with(str(self.root / "asr"), device="mps", compute_type="float16",
                                    language="ja", local_files_only=True, vad_model=vad)
            self.assertEqual(align.call_args.args[4], segments)
            self.assertEqual(os.environ["HF_HUB_OFFLINE"], "1")
            self.assertEqual(os.environ["PYANNOTE_METRICS_ENABLED"], "0")
            align.side_effect = RuntimeError("MPS backend out of memory")
            with self.assertRaises(RuntimeError):
                self.run_adapter()

    def test_japanese_sentence_offsets_and_quotes(self):
        for text, expected in (
            ("今日は東京です。明日は大阪です。", ["今日は東京です。", "明日は大阪です。"]),
            ("「本当！？」『はい。』次は？ いいよ! 大丈夫?", ["「本当！？」", "『はい。』", "次は？", "いいよ!", "大丈夫?"]),
            ("「行く？」と聞いた。答えは『はい！』。", ["「行く？」と聞いた。", "答えは『はい！』。"]),
            ("  朝です. 昼です．\r\n 夜です　\n\nまたね  ", ["朝です.", "昼です．", "夜です", "またね"]),
            (" \u3000\n\t", []),
            ("", []),
        ):
            with self.subTest(text=text):
                spans = list(wx._JapaneseSentences.span_tokenize(text))
                self.assertEqual([text[start:end] for start, end in spans], expected)
                self.assertTrue(all(0 <= start < end <= len(text) for start, end in spans))
                self.assertTrue(all(a[1] <= b[0] for a, b in zip(spans, spans[1:])))
                padded = wx._JapaneseSentences.for_alignment(text)
                aligned = list(wx._JapaneseSentences.span_tokenize(padded))
                self.assertEqual([padded[a:b] for a, b in aligned], expected)
                self.assertTrue(all(b == len(padded) or padded[b] == " " for _, b in aligned))

    def test_japanese_numbering_decimals_and_pauses(self):
        for phrase in ("1. 東京駅", "第１．新宿駅", "第三. 渋谷駅", "第2.3章です", "3.14と０．５です",
                       "ええと…待って", "もしもし……あのね", "えっと...東京", "はい。。。でも", "abc.jpです"):
            with self.subTest(phrase=phrase):
                text = phrase + "。次です。"
                self.assertEqual([text[a:b] for a, b in wx._JapaneseSentences.span_tokenize(text)],
                                 [phrase + "。", "次です。"])

    def test_original_alignment_with_japanese_sentence_boundaries_without_punkt(self):
        processor, model = Mock(), Mock()
        processor.from_pretrained.return_value.tokenizer.get_vocab.return_value = {"あ": 7, "<PAD>": 0}
        model.from_pretrained.return_value.eval.return_value.to.return_value = model
        model.parameters.return_value = [SimpleNamespace(device=SimpleNamespace(type="mps"))]
        model.buffers.return_value = []
        original = Mock(side_effect=AssertionError("unexpected Punkt lookup"))
        alignment = SimpleNamespace(nltk_load=original)
        segments = [{"text": "あ。い", "start": 0, "end": 1}]

        def align(inputs, supplied, metadata, audio, **kwargs):
            self.assertEqual(kwargs["device"], "mps")
            self.assertIs(supplied, model)
            self.assertEqual(metadata, {"language": "ja", "type": "huggingface", "dictionary": {"あ": 7, "<pad>": 0}})
            splitter = alignment.nltk_load("tokenizers/punkt_tab/english.pickle")
            self.assertEqual(list(splitter.span_tokenize("あ。い。")), [(0, 2), (2, 4)])
            # WhisperX slices text with an exclusive end but takes timestamps
            # through that index, skipping ASCII spaces in Japanese.
            text = inputs[0]["text"]
            times = iter([(0, 0.25), (0.25, 0.5), (0.5, 1)])
            chars = [None if c == " " else next(times) for c in text]
            result = []
            for start, end in splitter.span_tokenize(text):
                timed = [t for t in chars[start:end + 1] if t]
                result.append(dict(text=text[start:end], start=timed[0][0], end=timed[-1][1], words=timed))
            return {"segments": result}

        alignment.align = align
        modules = {"nltk": None,
                   "transformers": SimpleNamespace(Wav2Vec2ForCTC=model, Wav2Vec2Processor=processor),
                   "whisperx": SimpleNamespace(alignment=alignment)}
        with patch.dict(sys.modules, modules):
            args = (self.session, "mps", self.root, self.audio, segments, self.failure)
            self.assertEqual(wx._cues(wx._align(*args), 1000, self.failure), [
                {"start_ms": 0, "end_ms": 500, "text": "あ。"},
                {"start_ms": 500, "end_ms": 1000, "text": "い"},
            ])
            self.assertEqual(segments[0]["text"], "あ。い")
            self.assertIs(alignment.nltk_load, original)
            model.from_pretrained.assert_called_once_with(self.root / "ja", local_files_only=True,
                                                         trust_remote_code=False, use_safetensors=True)
            alignment.align = Mock(return_value={"segments": segments})
            with self.assertRaises(self.failure):
                wx._align(*args)
            alignment.align = Mock(side_effect=RuntimeError("alignment failed"))
            with self.assertRaises(RuntimeError):
                wx._align(*args)
            self.assertIs(alignment.nltk_load, original)
            original.assert_not_called()

    def test_cancellation_prevents_output(self):
        self.session.cancelled.set()
        with patch.object(self.engine, "extract_mono_audio", return_value=self.audio):
            self.assertEqual(self.engine.run(self.session, self.request), 0)
        self.session.emit.assert_called_once_with("cancelled")
        self.session.result.assert_not_called()
        self.assertFalse(self.request["output"].exists())
        self.types.assert_not_called()

    def test_clip_uses_exact_sample_boundaries(self):
        path = self.temp / "audio.wav"
        original = np.arange(16000, dtype="<i2")
        with wave.open(str(path), "wb") as data:
            data.setparams((1, 2, 16000, 0, "NONE", ""))
            data.writeframes(original.tobytes())
        audio = self.engine.extract_mono_audio(av, np, path, {"start_ms": 121, "end_ms": 853})
        np.testing.assert_array_equal(audio, original[121 * 16:853 * 16] / 32768)
