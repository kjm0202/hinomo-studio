"""Resolve the model scale per input and downsample completed RGB frames."""


class EngineFailure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def invalid(message):
    raise EngineFailure("INVALID_INPUT", message)


def parse_target(params, default_scale=2):
    scale = params.get("scale", default_scale)
    if type(scale) not in (int, float) or scale not in (1.5, 2, 3, 4):
        invalid("params.scale must be 1.5, 2, 3 or 4")
    if "output_size" not in params:
        return scale

    # A catalog or hardware preset can supply scale even for an exact target.
    size = params["output_size"]
    if not isinstance(size, dict) or set(size) != {"width", "height"}:
        invalid("params.output_size requires width and height")
    if any(type(n) is not int or n <= 0 or n % 2 for n in size.values()):
        invalid("params.output_size dimensions must be positive even integers")
    return size["width"], size["height"]


def resolve_target(target, width, height):
    if isinstance(target, tuple):
        out_width, out_height = target
        if out_width > width * 4 or out_height > height * 4:
            invalid("params.output_size cannot exceed 4x the input on either axis")
    else:
        # Round to the nearest even pixel (ties up) for the final 4:2:0 encode.
        out_width, out_height = (int(n * target + 1) // 2 * 2 for n in (width, height))
    scale = 2 if out_width <= width * 2 and out_height <= height * 2 else 4
    return scale, (out_width, out_height)


def finish_frame(rgb, size, cv2):
    if rgb.shape[:2] == size[::-1]:
        return rgb
    if rgb.shape[1] < size[0] or rgb.shape[0] < size[1]:
        raise EngineFailure("ENGINE_CRASH", "upscaled frame is smaller than the output size")
    return cv2.resize(rgb, size, interpolation=cv2.INTER_LANCZOS4)
