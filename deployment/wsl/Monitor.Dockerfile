# The live Brain image already contains the locked Python dependencies.
ARG BRAIN_BASE=canary-bots-wsl-brain:local
FROM ${BRAIN_BASE}

ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
WORKDIR /opt/canary-monitor
COPY deployment/brain/src/canary_brain ./canary_brain
ENTRYPOINT ["python", "-m", "canary_brain.monitor_cli"]
