# PP-OCR as a local service for `glb-line-reader --ocr http://host:port`.
#
#   docker build -t glb-ocr deploy/ocr
#   docker run -d --name glb-ocr -p 127.0.0.1:8096:8080 -v glb-ocr-models:/root/.paddlex glb-ocr
#
# The models (a few to some hundred megabytes) are fetched from PaddlePaddle's
# model hosting when the service first starts, and kept in the volume.
FROM python:3.12-slim
RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends libgl1 libglib2.0-0 libgomp1 \
    && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir paddlepaddle==3.3.1 paddleocr==3.8.0
ENV PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK=True
COPY server.py /srv/server.py
EXPOSE 8080
CMD ["python", "/srv/server.py"]
