import importlib.util
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import numpy as np

import watermark_detect as wm
from watermark_detect import Detection, EngineFailure


def config(**kwargs):
    return wm.parse_auto_detect({"enabled": True, **kwargs})


class WatermarkTests(unittest.TestCase):
    def test_bounds(self):
        self.assertEqual(wm.normalize_box([0, 0, 1, 1]), (0, 0, 1, 1))
        self.assertEqual(wm.normalize_box([-.25, .75, .5, .5], clamp=True), (0, .75, .25, .25))
        for box in (None, [], [0, 0, 1], [0, 0, 1, True], [0, 0, 0, 1], [0, 0, -1, 1],
                    [0, 0, 1, float("nan")], [0, float("inf"), 1, 1], [.8, 0, .3, 1]):
            with self.subTest(box=box), self.assertRaises(EngineFailure):
                wm.normalize_box(box)
        with self.assertRaises(EngineFailure):
            wm.normalize_box([2, 0, 1, 1], clamp=True)

    def test_invalid_options(self):
        for patch_data in ({"enabled": 1}, {"sample_interval_frames": 0}, {"padding_px": -1},
                           {"dilate_px": False}, {"min_iou": 1.1}, {"max_track_distance": -.1},
                           {"keep_zone_overlap_threshold": float("nan")}, {"model_id": ""},
                           {"backend": "fake"}, {"prompts": "logo"}, {"target_texts": ["re:["]},
                           {"preserve_texts": [None]}, {"dry_run_detections": {"-1": []}},
                           {"dry_run_detections": [{"box": [0, 0, 1, 1], "text": 1}]}):
            with self.subTest(options=patch_data), self.assertRaises(EngineFailure) as failure:
                config(**patch_data)
            self.assertEqual(failure.exception.code, "INVALID_INPUT")

    def test_text_priority_and_final_preservation(self):
        cfg = config(target_texts=["A.B", r"re:^wm\d+$"], preserve_texts=["re:subtitle", "wm2"])
        items = [Detection((i/8, 0, .125, .5), text) for i, text in
                 enumerate(("a.b", "axb", "WM1", "wm2", "A.B Subtitle", "unrelated"))]
        selected, keep = wm.select(items, cfg, [])
        self.assertEqual(selected, [items[0], items[2]])
        mask = wm.render_mask(80, 20, [(0, 0, 1, 1)], selected, [], cfg, 4, keep)
        self.assertFalse(mask[:10, 30:50].any())
        self.assertTrue(mask[10:, :].all())

    def test_threshold_inclusive_and_clear_after_expansion(self):
        cfg = config(backend="dry_run", padding_px=5, dilate_px=3)
        d = Detection((0, 0, 1, 1))
        partial = wm.render_mask(80, 20, [], [d], [(0, 0, .15, 1)], cfg)
        self.assertFalse(partial[:, :12].any())
        self.assertTrue(partial[:, 12:].all())
        edge = Detection((0, 0, .5, 1))
        clipped = wm.render_mask(80, 20, [], [edge], [(0, 0, .075, 1)], cfg)
        self.assertFalse(clipped[:, 40:].any())
        zones = [(0, 0, .125, 1)]
        self.assertEqual(wm.select([d], cfg, zones)[0], [d])
        mask = wm.render_mask(80, 20, [d.box], [d], zones, cfg, 4)
        self.assertFalse(mask[:, :10].any())
        self.assertTrue(mask[:, 10:].all())
        small = Detection((.25, .25, .25, .25))
        mask = wm.render_mask(80, 40, [], [small], zones, cfg, 4)
        self.assertFalse(mask[:, :10].any())
        self.assertTrue(mask[0, 10:52].all())
        self.assertFalse(mask[:, 52:].any())

    def test_motion_until_keep_zone(self):
        cfg = config(backend="dry_run")
        zones = [(.5, 0, .25, 1)]
        a, b = [wm.select([Detection((x, .25, .0625, .125))], cfg, zones)[0]
                for x in (.25, .5)]
        masks = [wm.render_mask(160, 80, [], wm.interpolate(a, b, i / 4, cfg), zones, cfg)
                 for i in range(5)]
        self.assertEqual([np.count_nonzero(mask) for mask in masks], [100, 100, 100, 100, 0])
        self.assertFalse(any(mask[:, 80:120].any() for mask in masks))

    def test_auto_requires_targets_or_manual_mask(self):
        for backend in ("auto", "florence2"):
            for items in ([], ["   "]):
                with self.assertRaises(EngineFailure) as failure:
                    config(backend=backend, target_texts=items, prompts=items)
                self.assertEqual(failure.exception.code, "INVALID_INPUT")
            for field in ("target_texts", "prompts"):
                self.assertTrue(config(backend=backend, **{field: ["logo"]})["enabled"])
            self.assertTrue(wm.parse_auto_detect({"enabled": True, "backend": backend},
                                                 has_manual_mask=True)["enabled"])
        with self.assertRaises(EngineFailure):
            config(preserve_texts=["subtitle"])

    def test_ocr_requires_explicit_targets_and_excludes_subtitles(self):
        subtitle = Detection((0, 0, .5, .5), "subtitle")
        with patch.object(wm, "_ocr", return_value=lambda *_: [subtitle]) as ocr:
            for prompts in ([], ["logo"]):
                with self.assertRaises(EngineFailure) as failure:
                    cfg = config(backend="ocr", prompts=prompts, target_texts=[])
                    wm.make_detector(cfg, private_mode=True, allow_download=False)
                self.assertEqual(failure.exception.code, "INVALID_INPUT")
                self.assertIn("target_texts", str(failure.exception))
            ocr.assert_not_called()
            cfg = config(backend="ocr", target_texts=["logo"])
            detect = wm.make_detector(cfg, private_mode=True, allow_download=False)
            for i in range(5):
                selected, _ = wm.select(detect(i, None), cfg, [])
                self.assertFalse(wm.render_mask(60, 40, [], selected, [], cfg).any())
            logo = Detection((.5, 0, .5, .5), "logo")
            self.assertEqual(wm.select([subtitle, logo], cfg, [])[0], [logo])

    def test_visual_prompt_cannot_fall_back_to_unrestricted_ocr(self):
        cfg = config(prompts=["logo"])
        with patch.object(wm, "_florence", side_effect=EngineFailure("UNSUPPORTED", "fixture")), \
             patch.object(wm, "_ocr", return_value=lambda *_: [Detection((0, 0, 1, 1), "subtitle")]) as ocr:
            with self.assertRaises(EngineFailure):
                wm.make_detector(cfg, private_mode=True, allow_download=False)
            ocr.assert_not_called()

    def test_interpolation_matches_once_by_distance_and_iou(self):
        cfg = config(backend="dry_run")
        a = Detection((0, 0, .125, .125))
        b = Detection((.25, 0, .125, .125))
        c = Detection((.5, .5, .25, .25))
        d = Detection((.625, .5, .25, .25))
        middle = wm.interpolate([a, c], [d, b], .5, cfg)
        self.assertCountEqual([v.box[0] for v in middle], [.125, .5625])
        self.assertEqual(len(wm.interpolate([a, a], [b], .5, cfg)), 1)
        self.assertEqual(wm.interpolate([a], [d], .5, cfg), [])
        self.assertEqual(len(wm.interpolate([c], [d], .5, config(backend="dry_run", max_track_distance=0))), 1)
        zones = [(.125, 0, .125, .125)]
        self.assertFalse(wm.render_mask(80, 80, [], wm.interpolate([a], [b], .5, cfg),
                                        zones, cfg, 10).any())

    def test_dry_run_and_disabled(self):
        cfg = config(backend="dry_run", dry_run_detections={"4": [{"box": [0, 0, 1, 1], "text": "A"}]})
        detect = wm.make_detector(cfg, private_mode=True, allow_download=False)
        self.assertEqual(detect(4, None), [Detection((0, 0, 1, 1), "A")])
        self.assertEqual(detect(5, None), [])
        cfg["enabled"] = False
        self.assertEqual(wm.make_detector(cfg, private_mode=False, allow_download=True)(4, None), [])

    def test_missing_model_before_heavy_import(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(sys.modules, {"torch": None}):
            for private, download in ((True, True), (False, False)):
                with self.assertRaises(EngineFailure) as failure:
                    wm.make_detector(config(backend="florence2", model_id=tmp, prompts=["logo"]),
                                     private_mode=private, allow_download=download)
                self.assertEqual(failure.exception.code, "MODEL_MISSING")

    def test_unsupported_and_auto_fallback(self):
        with patch.dict(sys.modules, {"torch": None, "rapidocr_onnxruntime": None, "easyocr": None}):
            for backend in ("florence2", "ocr"):
                with self.assertRaises(EngineFailure) as failure:
                    wm.make_detector(config(backend=backend, target_texts=["logo"]), private_mode=False, allow_download=True)
                self.assertEqual(failure.exception.code, "UNSUPPORTED")
        rapid = Mock()
        rapid.RapidOCR.return_value.return_value = ([[[[0, 0], [4, 0], [4, 2], [0, 2]], "abc", .9]], [])
        with patch.dict(sys.modules, {"torch": None, "rapidocr_onnxruntime": rapid}):
            detect = wm.make_detector(config(target_texts=["abc"]), private_mode=False, allow_download=True)
            self.assertEqual(detect(0, np.zeros((4, 8, 3), np.uint8)), [Detection((0, 0, .5, .5), "abc")])

    def test_easyocr_download_guard(self):
        easy = Mock()
        easy.__spec__ = Mock()
        with tempfile.TemporaryDirectory() as tmp, patch.dict(wm.os.environ, {"EASYOCR_MODULE_PATH": tmp}):
            with patch.dict(sys.modules, {"rapidocr_onnxruntime": None, "easyocr": easy}):
                with self.assertRaises(EngineFailure) as failure:
                    wm.make_detector(config(backend="ocr", target_texts=["logo"]), private_mode=False, allow_download=False)
                self.assertEqual(failure.exception.code, "MODEL_MISSING")
                easy.Reader.assert_not_called()
                weights = Path(tmp) / "model"
                weights.mkdir()
                for name in ("craft_mlt_25k.pth", "english_g2.pth"):
                    (weights / name).write_bytes(b"fixture")
                wm.make_detector(config(backend="ocr", target_texts=["logo"]), private_mode=True, allow_download=True)
                easy.Reader.assert_called_once_with(["en"], download_enabled=False)

    def test_florence_tasks(self):
        transformers, torch = Mock(), Mock()
        torch.inference_mode.return_value = lambda fn: fn
        processor = transformers.AutoProcessor.from_pretrained.return_value
        processor.return_value.to.return_value = {}
        processor.batch_decode.return_value = ["generated"]
        processor.post_process_generation.return_value = {
            "<CAPTION_TO_PHRASE_GROUNDING>": {"bboxes": [[0, 0, 4, 2]], "labels": ["logo"]},
            "<OCR_WITH_REGION>": {"quad_boxes": [[0, 0, 4, 0, 4, 2, 0, 2]], "labels": ["abc"]},
        }
        with patch.dict(sys.modules, {"transformers": transformers, "torch": torch}):
            detect = wm.make_detector(config(prompts=["logo"], target_texts=["abc"]),
                                      private_mode=False, allow_download=True)
            results = detect(0, np.zeros((4, 8, 3), np.uint8))
            self.assertEqual([d.text for d in results], ["logo", "abc"])
            self.assertEqual(results[1].box, (0, 0, .5, .5))
            subtitle = Detection((.5, 0, .5, .5), "subtitle")
            selected, keep = wm.select([results[0], subtitle], config(prompts=["logo"], preserve_texts=["subtitle"]), [])
            self.assertEqual(selected, [results[0]])
            self.assertEqual(keep, [Detection(subtitle.box)])
            self.assertEqual(wm.select([subtitle], config(target_texts=["logo"]), [])[0], [])


class ProPainterAdapterTests(unittest.TestCase):
    def setUp(self):
        import hashlib
        path = Path(__file__).resolve().parents[1] / "watermark-propainterx" / "entrypoint.py"
        spec = importlib.util.spec_from_file_location("propainterx", path)
        engine = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"hinomo_ipc": Mock()}), patch.object(sys, "path", sys.path.copy()):
            spec.loader.exec_module(engine)

        self.engine = engine
        self.path = path
        hashes = {name: hashlib.sha256(b"fixture").hexdigest() for name in engine.WEIGHTS}
        self.enterContext(patch.object(engine, "WEIGHTS", hashes))

    def _diffueraser_adapter(self):
        path = self.path.parents[1] / "watermark-diffueraser" / "entrypoint.py"
        spec = importlib.util.spec_from_file_location("diffueraser", path)
        adapter = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"hinomo_ipc": Mock()}), patch.object(sys, "path", sys.path.copy()):
            spec.loader.exec_module(adapter)
        return adapter

    def test_diffueraser_selects_fp16_only_when_default_weights_are_absent(self):
        adapter = self._diffueraser_adapter()
        with tempfile.TemporaryDirectory() as tmp:
            model = Path(tmp)
            with self.assertRaisesRegex(adapter.EngineFailure, "model_index.json"):
                adapter.validate_model_folder(model)
            (model / "model_index.json").write_text("{}")
            unet = model / "unet"
            unet.mkdir()
            self.assertEqual(adapter.pipeline_weight_options(model), {})
            (unet / "diffusion_pytorch_model.fp16.safetensors").touch()
            self.assertEqual(adapter.pipeline_weight_options(model), {"variant": "fp16"})
            (unet / "diffusion_pytorch_model.safetensors").touch()
            self.assertEqual(adapter.pipeline_weight_options(model), {})

    def test_sd_inpaint_preserves_shape_and_bounds(self):
        adapter = self._diffueraser_adapter()
        self.assertEqual(adapter.sd_inpaint_size(160, 112, 512), (320, 224))
        self.assertEqual(adapter.sd_inpaint_size(400, 800, 512), (256, 512))
        self.assertEqual(adapter.sd_inpaint_size(1919, 1080, 256), (256, 144))
        self.assertEqual(adapter.sd_inpaint_size(3, 2, 512), (64, 64))

    def test_filtered_inpaint_keeps_original_pixels_and_warns_once(self):
        from contextlib import nullcontext
        from types import SimpleNamespace

        adapter = self._diffueraser_adapter()
        torch = Mock(inference_mode=nullcontext)
        session = Mock()
        pipe = Mock()
        pipe.to.return_value = pipe
        pipe.return_value = SimpleNamespace(nsfw_content_detected=[True], images=[])
        pipe.unet.config.in_channels = 9
        pipe.unet.config.sample_size = 64
        pipe.vae_scale_factor = 8
        loader = Mock()
        loader.from_pretrained.return_value = pipe
        modules = {
            "torch": torch, "accelerate": Mock(), "peft": Mock(), "transformers": Mock(),
            "PIL": SimpleNamespace(Image=Mock()),
            "diffusers": SimpleNamespace(DiffusionPipeline=loader, StableDiffusionInpaintPipeline=Mock),
        }
        frame = np.full((112, 160, 3), 150, np.uint8)
        boxes = adapter.region_boxes([[0.4, 0.2, 0.4, 0.2]], 160, 112, 64)
        with tempfile.TemporaryDirectory() as tmp, patch.dict(sys.modules, modules), \
                patch.object(adapter.hinomo_device, "select_torch_device", return_value="cuda"):
            model = Path(tmp)
            (model / "model_index.json").write_text("{}")
            request = dict(device="rocm", model_path=model, max_img_size=960, num_inference_steps=20)
            inpaint = adapter.build_diffueraser_chunk_inpainter(request, Mock(), np, session)
            for _ in range(2):
                self.assertTrue(np.all(inpaint([frame], boxes, 64)[0] == 150))
        self.assertEqual(pipe.call_count, 2)
        self.assertEqual(torch.Generator.call_count, 2)
        self.assertEqual(pipe.call_args.kwargs["num_inference_steps"], 20)
        self.assertTrue(loader.from_pretrained.call_args.kwargs["use_safetensors"])
        self.assertTrue(loader.from_pretrained.call_args.kwargs["local_files_only"])
        self.assertFalse(loader.from_pretrained.call_args.kwargs["trust_remote_code"])
        session.emit.assert_called_once()
        self.assertEqual(session.emit.call_args.args, ("warning",))

    def test_diffueraser_rejects_executable_models_without_importing_them(self):
        adapter = self._diffueraser_adapter()
        with tempfile.TemporaryDirectory() as tmp:
            model = Path(tmp)
            (model / "model_index.json").write_text("{}")
            adapter.validate_model_folder(model)
            (model / "pipeline.py").write_text("raise AssertionError()")
            with self.assertRaises(adapter.EngineFailure):
                adapter.validate_model_folder(model)

    def test_seed_source_override_never_falls_back(self):
        import os
        sdk = self.engine.sdk
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"HINOMO_DATA_DIR": tmp}):
            os.environ.pop("HINOMO_SEEDVR2_DIR", None)
            os.environ.pop("HINOMO_MANAGED_SEEDVR2_DIR", None)
            root = Path(tmp)
            script = root / "sources/seedvr2/f7362118d67db1045f4374428a0f5c814c7d0b7a/inference_cli.py"
            script.parent.mkdir(parents=True)
            script.touch()
            self.assertEqual(sdk.seed_script(), script.resolve())
            os.environ["HINOMO_MANAGED_SEEDVR2_DIR"] = tmp
            (root / script.name).touch()
            self.assertEqual(sdk.seed_script(), (root / script.name).resolve())
            os.environ["HINOMO_SEEDVR2_DIR"] = str(root / "missing")
            with self.assertRaisesRegex(sdk.EngineFailure, "HINOMO_SEEDVR2_DIR"):
                sdk.seed_script()

    def test_auto_download_preserves_overlapping_source_weights(self):
        import hashlib
        import io
        import os
        sdk = self.engine.sdk
        engine_id = "upscale-seedvr2-3b"
        request = dict(model_path=None, allow_download=True, private_mode=False)
        data = b"replacement"
        session = Mock(cancelled=threading.Event())
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"HINOMO_DATA_DIR": tmp,
                "HINOMO_OFFLINE": "0"}), patch("urllib.request.urlopen", return_value=io.BytesIO(data)) as fetch:
            root = sdk.resolve_default_model_dir(engine_id)
            (root / "src").mkdir(parents=True)
            weight = root / "seed.safetensors"
            weight.write_bytes(b"original-user-weight")
            manifest = {weight.name: ("https://example.invalid/", hashlib.sha256(data).hexdigest())}
            for key in ("HINOMO_SEEDVR2_DIR", "HINOMO_MANAGED_SEEDVR2_DIR", "HINOMO_PROPAINTERX_DIR"):
                for source in (root, root.parent, root / "src"):
                    with self.subTest(key=key, source=source), patch.dict(os.environ, {key: str(source)}):
                        with self.assertRaisesRegex(sdk.EngineFailure, "overlap"):
                            sdk.prepare_weights(session, engine_id, request, manifest)
                        self.assertEqual(weight.read_bytes(), b"original-user-weight")
            fetch.assert_not_called()
            self.assertFalse(list(root.glob("*.part")))

    def test_verified_download_and_offline(self):
        import io
        import os
        engine = self.engine
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {
            "HINOMO_DATA_DIR": tmp, "HINOMO_PROPAINTERX_DIR": tmp, "HINOMO_PROPAINTERX_ACCEPTED": "0"
        }), patch("urllib.request.urlopen", side_effect=lambda *a, **kw: io.BytesIO(b"fixture")) as fetch:
            root = Path(tmp)
            checkout = root / "checkout"
            checkout.mkdir()
            os.environ["HINOMO_PROPAINTERX_DIR"] = str(checkout)
            (checkout / "inference_propainter.py").touch()
            session = Mock(cancelled=threading.Event())
            with self.assertRaises(engine.EngineFailure):
                engine.prepare_model(session, dict(offline=False))
            os.environ["HINOMO_PROPAINTERX_ACCEPTED"] = "1"
            with self.assertRaises(engine.EngineFailure):
                engine.prepare_model(session, dict(offline=True))
            fetch.assert_not_called()
            _, weights = engine.prepare_model(session, dict(offline=False))
            self.assertEqual(fetch.call_count, 3)
            fetch.side_effect = AssertionError("unexpected network")
            self.assertEqual(engine.prepare_model(session, dict(offline=True))[1], weights)
            (weights / "ProPainter.pth").write_bytes(b"bad")
            with self.assertRaises(engine.EngineFailure):
                engine.prepare_model(session, dict(offline=True))
            fetch.side_effect = lambda *a, **kw: io.BytesIO(b"wrong")
            with self.assertRaises(engine.EngineFailure):
                engine.prepare_model(session, dict(offline=False))
            self.assertEqual((weights / "ProPainter.pth").read_bytes(), b"bad")
            self.assertFalse(list(weights.glob("*.part")))
            os.environ["HINOMO_MANAGED_PROPAINTERX_DIR"] = str(checkout)
            os.environ["HINOMO_PROPAINTERX_DIR"] = ""
            with self.assertRaisesRegex(engine.EngineFailure, "HINOMO_PROPAINTERX_DIR"):
                engine.prepare_model(session, dict(offline=True))

    def test_managed_propainter_optimized_tensors(self):
        import os
        from types import SimpleNamespace

        root = os.getenv("HINOMO_MANAGED_PROPAINTERX_DIR")
        if not root or not os.getenv("HINOMO_DATA_DIR"):
            self.skipTest("requires managed ProPainterX sources and local weights")
        import torch
        if not torch.version.hip or not torch.cuda.is_available():
            self.skipTest("requires ROCm")
        with patch.object(sys, "path", [root, *sys.path]), torch.inference_mode():
            from model.modules.flow_comp_raft import RAFT_bi
            from model.modules.sparse_transformer import SparseWindowAttention

            torch.manual_seed(41)
            path = Path(os.environ["HINOMO_DATA_DIR"]) / "models/watermark-propainterx/raft-things.pth"
            raft = RAFT_bi(str(path), torch.device("cuda")).eval()
            frames = torch.rand(1, 4, 3, 128, 160, device="cuda") * 2 - 1
            expected = raft(frames, iters=20)
            self.engine.optimize_raft(raft.fix_raft, torch)
            for ref, actual in zip(expected, raft(frames, iters=20)):
                self.assertTrue(torch.equal(ref, actual))

            # Check both directions including the values inside the mask.
            with patch.object(torch, "__version__", torch.__version__.partition("+")[0]):
                from model.recurrent_flow_completion import RecurrentFlowCompleteNet
            completion = RecurrentFlowCompleteNet(
                str(path.with_name("recurrent_flow_completion.pth")), encoder_chunk_size=10
            ).cuda().eval()
            with torch.autocast("cuda", dtype=torch.float16):
                flows = [torch.randn(1, 5, 2, 128, 160, device="cuda") for _ in range(2)]
                masks = (torch.rand(1, 6, 1, 128, 160, device="cuda") > 0.6).float()
                expected = completion.forward_bidirect_flow(flows, masks)[0]
                self.engine.optimize_flow_completion(completion, torch)
                actual = completion.forward_bidirect_flow(flows, masks)[0]
                for ref, result in zip(expected, actual):
                    self.assertTrue(torch.equal(ref, result))

            attention = SparseWindowAttention(512, 4, (5, 9)).eval().cuda()
            reference = attention.forward
            block = SimpleNamespace(attention=attention)
            model = SimpleNamespace(transformers=SimpleNamespace(transformer=[block]))
            self.engine.optimize_attention(model, torch)
            for half in (True, False):
                with torch.autocast("cuda", enabled=half):
                    for height, width in ((10, 18), (11, 19), (10, 18)):
                        x = torch.randn(1, 5, height, width, 512, device="cuda")
                        mask = torch.zeros(1, 3, height, width, 1, device="cuda")
                        for rows in (0, 3, height):
                            mask[:, :, :rows] = 1
                            indices = torch.arange(1, 5, 2)
                            ref = reference(x, mask, indices)
                            actual = attention(x, mask, indices)
                            self.assertTrue(torch.equal(ref, actual), (half, height, width, rows))

    def test_propainter_constructors_reuse_only_matching_weights_and_settings(self):
        from types import SimpleNamespace

        constructors = [Mock(side_effect=lambda *args, **kwargs: object()) for _ in range(3)]
        raft = SimpleNamespace(RAFT_bi=constructors[0])
        flow = SimpleNamespace(RecurrentFlowCompleteNet=constructors[1])
        paint = SimpleNamespace(InpaintGenerator=constructors[2])
        modules = {"model": SimpleNamespace(recurrent_flow_completion=flow, propainter=paint),
                   "model.modules": SimpleNamespace(flow_comp_raft=raft)}
        with patch.dict(sys.modules, modules), patch("builtins.print"):
            self.engine.reuse_models()
            for factory in (raft.RAFT_bi, flow.RecurrentFlowCompleteNet, paint.InpaintGenerator):
                self.assertIs(factory("w", option=1), factory("w", option=1))
            for constructor in constructors:
                constructor.assert_called_once_with("w", option=1)
            self.assertIsNot(paint.InpaintGenerator("w", option=1), paint.InpaintGenerator("w", option=2))
            self.assertIsNot(raft.RAFT_bi("w", option=1), raft.RAFT_bi("other", option=1))

    def test_cli_mask_and_compositing(self):
        import cv2
        engine, path = self.engine, self.path

        def simulate(args, *, cwd, **kwargs):
            self.assertEqual(args[args.index("--flow_model")+1], "raft")
            self.assertEqual({p.name for p in (cwd / "weights").iterdir()}, set(engine.WEIGHTS))
            self.assertIn("--inference", args)
            self.assertIn("--no-fp16", args)
            self.assertEqual(args[args.index("--mask_dilation")+1], "0")
            masks = Path(args[args.index("-m")+1])
            target = Path(args[args.index("-o")+1]) / "input" / "frames"
            target.mkdir(parents=True)
            for i, png in enumerate(sorted(masks.glob("*.png"))):
                mask = cv2.imread(str(png), 0)
                self.assertEqual(np.count_nonzero(mask), 100)
                self.assertTrue(cv2.imwrite(str(target / f"{i:04}.png"), np.full((*mask.shape, 3), 255, np.uint8)))
            from contextlib import nullcontext
            child = Mock(returncode=0)
            child.poll.return_value = 0
            return nullcontext(child)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in engine.WEIGHTS:
                (root / name).write_bytes(b"fixture")
            params = dict(crop_padding=3, dry_run_inpaint=False, fp16=False, neighbor_length=10,
                          ref_stride=10, subvideo_length=80, raft_iter=20, offline=True)
            batch = []
            for col in (10, 40):
                mask = np.zeros((60, 80), np.uint8)
                mask[10:20, col:col+10] = 255
                batch.append((np.zeros((60, 80, 3), np.uint8), mask))
            with patch.object(engine.subprocess, "Popen", simulate), engine.InferenceWorker((path, root), root) as worker:
                engine.inpaint(Mock(cancelled=threading.Event()), batch, params, worker, root, 0, 2)
            for frame, mask in batch:
                np.testing.assert_array_equal(frame[:, :, 0], mask)


if __name__ == "__main__":
    unittest.main()
