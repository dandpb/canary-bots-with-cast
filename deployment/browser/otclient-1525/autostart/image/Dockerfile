FROM python@sha256:e7eb637a371cde6969075753238611dfda78dc9eeea4b5790708ebf4f1addee7
WORKDIR /opt/otclient
COPY requirements.txt .
RUN pip install --disable-pip-version-check --no-cache-dir --only-binary=:all: -r requirements.txt
COPY servidor.py perfil.py ./
# Only change internal Docker routing. Keep the browser origin, public game
# address validation and all browser-facing ports on their loopback values.
RUN python - <<'PY'
from pathlib import Path
source = Path('servidor.py')
text = source.read_text()
for old, new in [
    ('f"http://127.0.0.1:{config.web}/login.php"', '"http://web:80/login.php"'),
    ('asyncio.open_connection("127.0.0.1",', 'asyncio.open_connection("game",'),
    ('host="127.0.0.1",', 'host="0.0.0.0",'),
]:
    assert text.count(old)==1, old
    text = text.replace(old,new)
source.write_text(text)
PY
RUN mkdir -p runtime/local && python -m compileall -q .
USER 65532:65532
CMD ["python", "-B", "-u", "servidor.py"]
