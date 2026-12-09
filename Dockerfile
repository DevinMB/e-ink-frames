FROM python:3.13-slim

# Debian security fixes land between base image releases, and CI's Trivy gate
# fails on fixable HIGH and CRITICAL findings.
RUN apt-get update \
    && apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 appuser \
    && useradd -u 1000 -g 1000 -m -s /usr/sbin/nologin appuser

ARG COMMIT=dev
ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    DATA_DIR=/data \
    APP_COMMIT=${COMMIT}

WORKDIR /app

COPY server/requirements.txt ./requirements.txt
# Uninstall pip/setuptools/wheel after installing deps so Trivy only scans runtime code.
RUN pip install --no-cache-dir -r requirements.txt \
    && pip check \
    && pip uninstall -y pip setuptools wheel 2>/dev/null || true \
    && rm -rf /usr/local/lib/python*/ensurepip /root/.cache/pip

COPY server/app ./app
COPY server/tests ./tests

RUN mkdir -p /data/media && chown -R 1000:1000 /app /data

USER 1000:1000

EXPOSE 8088

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD ["python3", "-c", "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8088/health', timeout=3)"]

CMD ["uvicorn", "app.main:app", "--host", "0.0.0.0", "--port", "8088"]
