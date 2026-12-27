"""PP-OCR as a service the reader of LINE can ask: `glb-line-reader --ocr http://host:port`.

The reader sends one piece of the screen at a time, the way it asks a vision model
(`POST /v1/chat/completions`, the picture as a data URL in the message), and gets back the
words in it. Nothing is kept and nothing leaves this program.

    GLB_OCR_MODEL   which models: PP-OCRv6_small (default), PP-OCRv6_tiny,
                    PP-OCRv6_medium, PP-OCRv5_mobile, PP-OCRv5_server
    GLB_OCR_REC_DIR a folder with a recognition model of your own (one fine-tuned from the
                    model named above and exported by PaddleOCR), used in its place
    GLB_OCR_BREAK   a line that ends this many line heights before the widest line is
                    followed by a line break of the writer (default 1.5)
    GLB_OCR_PORT    where to listen (default 8080)
    GLB_OCR_LINE    pieces no higher than this many pixels are read as one line without
                    looking for lines first, which is several times faster (default 0: never)
"""

import base64
import io
import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import numpy
from paddleocr import PaddleOCR, TextRecognition
from PIL import Image

MODEL = os.environ.get("GLB_OCR_MODEL", "PP-OCRv6_small")
PORT = int(os.environ.get("GLB_OCR_PORT", "8080"))
ONE_LINE = int(os.environ.get("GLB_OCR_LINE", "0"))
REC_DIR = os.environ.get("GLB_OCR_REC_DIR") or None
# How many heights of a line one must end before the widest for a line break to follow it.
# Signs no space comes before: a line that begins with one goes on a word (an address, mostly).
CLOSING = set("./?&=_#%:;,)!]}")
BREAK = float(os.environ.get("GLB_OCR_BREAK", "1.5"))

# The detector of PaddlePaddle 3.3 fails with oneDNN on, so it is left off for it.
WHOLE = PaddleOCR(
    text_detection_model_name=f"{MODEL}_det",
    text_recognition_model_name=f"{MODEL}_rec",
    text_recognition_model_dir=REC_DIR,
    use_doc_orientation_classify=False,
    use_doc_unwarping=False,
    use_textline_orientation=False,
    enable_mkldnn=False,
)
LINE = TextRecognition(model_name=f"{MODEL}_rec", model_dir=REC_DIR)
# The models answer one question at a time.
TURN = threading.Lock()


def wide(character):
    """Whether a character is of a script written without spaces between words."""
    return ord(character) >= 0x2E80


def joined(lines):
    """The lines of a piece as one text. `lines` are (box, text) from the top down.

    A line that ends well before the right edge of the widest one was ended by the writer:
    a line break follows it. Any other was only wrapped by the screen: wrapped lines of
    Chinese have nothing between them, those of words a space.
    """
    lines = [(box, text.strip()) for box, text in lines if text.strip()]
    if not lines:
        return ""
    right = max(box[2] for box, _ in lines)
    text = ""
    before = None
    for box, line in lines:
        if before is not None:
            high = before[3] - before[1]
            same_row = abs((box[1] + box[3]) - (before[1] + before[3])) < high
            if not same_row and right - before[2] > high * BREAK:
                text += "\n"
            elif not (wide(text[-1]) or wide(line[0]) or line[0] in CLOSING):
                text += " "
        text += line
        before = box
    return text


def read(picture):
    """The words in a picture, from the top down."""
    pixels = numpy.asarray(picture.convert("RGB"))[:, :, ::-1].copy()
    with TURN:
        if picture.height <= ONE_LINE:
            return LINE.predict(input=pixels, batch_size=1)[0]["rec_text"].strip()
        found = WHOLE.predict(pixels)[0]
    lines = sorted(
        zip(found["rec_boxes"], found["rec_texts"]),
        # Lines by their middle, in steps of a third of a line's height.
        key=lambda line: (
            round((line[0][1] + line[0][3]) / 2 / max((line[0][3] - line[0][1]) / 3, 1)),
            line[0][0],
        ),
    )
    return joined(lines)


def picture_of(request):
    """The first picture of a request in the form of a chat with a vision model."""
    for message in request.get("messages", []):
        content = message.get("content")
        for part in content if isinstance(content, list) else []:
            url = (part.get("image_url") or {}).get("url", "")
            if url.startswith("data:") and "," in url:
                return Image.open(io.BytesIO(base64.b64decode(url.split(",", 1)[1])))
    return None


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def answer(self, status, body):
        data = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.answer(200, {"status": "ok", "model": MODEL})

    def do_POST(self):
        try:
            request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
            picture = picture_of(request)
            if picture is None:
                return self.answer(400, {"error": "no picture in the request"})
            began = time.time()
            text = read(picture)
            self.answer(
                200,
                {
                    "model": MODEL,
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": text}}],
                    "timings": {"seconds": round(time.time() - began, 3)},
                },
            )
        except Exception as error:  # the reader is told, the service goes on
            self.answer(500, {"error": type(error).__name__})

    def log_message(self, *_):
        pass  # what is read is nobody's business, and neither is when


if __name__ == "__main__":
    print(f"{MODEL} listens on port {PORT}", flush=True)
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()
