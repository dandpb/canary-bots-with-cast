(() => {
  'use strict';

  let nextId = 0;

  function create(host) {
    const choiceId = `native-media-choice-${++nextId}`;
    host.classList.add('native-media');
    host.innerHTML = `
      <p class="native-media-empty" hidden></p>
      <div class="native-media-body" hidden>
        <div class="native-media-choice" hidden>
          <label for="${choiceId}">Visual original</label>
          <select id="${choiceId}"></select>
        </div>
        <div class="native-media-stage" role="img"><canvas aria-hidden="true"></canvas></div>
        <p class="native-media-caption"></p>
        <p class="native-media-frame" hidden></p>
        <div class="native-media-controls" hidden>
          <button type="button" class="native-media-play">Animar sprite</button>
          <button type="button" class="native-media-step">Avançar quadro</button>
        </div>
      </div>
      <p class="native-media-status" role="status"></p>`;

    const body = host.querySelector('.native-media-body');
    const empty = host.querySelector('.native-media-empty');
    const choicePanel = host.querySelector('.native-media-choice');
    const choice = host.querySelector('select');
    const stage = host.querySelector('.native-media-stage');
    const canvas = host.querySelector('canvas');
    const context = canvas.getContext('2d');
    const caption = host.querySelector('.native-media-caption');
    const frameText = host.querySelector('.native-media-frame');
    const controls = host.querySelector('.native-media-controls');
    const play = host.querySelector('.native-media-play');
    const step = host.querySelector('.native-media-step');
    const status = host.querySelector('.native-media-status');
    const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
    let sequences = [];
    let sequence;
    let sprite;
    let frame = 0;
    let playbackTimer;
    let paused = false;
    let loadNumber = 0;

    function draw() {
      if (!sprite || !sequence) return;
      const {width, height, frameCount} = sequence;
      const columns = sequence.columns || frameCount;
      context.clearRect(0, 0, width, height);
      context.drawImage(sprite, frame % columns * width, Math.floor(frame / columns) * height,
        width, height, 0, 0, width, height);
      frameText.textContent = `Quadro ${frame + 1} de ${frameCount}`;
    }

    function updateControls() {
      const animated = !!sprite && sequence.frameCount > 1;
      controls.hidden = !animated;
      frameText.hidden = !animated;
      play.hidden = reduceMotion.matches;
      play.textContent = playbackTimer !== undefined ? 'Pausar sprite' : paused ? 'Continuar sprite' : 'Animar sprite';
    }

    function stop() {
      clearTimeout(playbackTimer);
      playbackTimer = undefined;
      updateControls();
    }

    function advancePlayback() {
      const delay = Array.isArray(sequence.frameMs) ? sequence.frameMs[frame] : sequence.frameMs;
      playbackTimer = setTimeout(() => {
        if (frame + 1 >= sequence.frameCount) {
          paused = false;
          stop();
          status.textContent = 'Animação do sprite concluída.';
          return;
        }
        frame += 1;
        draw();
        advancePlayback();
      }, Math.max(16, Number(delay) || 100));
    }

    function selectSequence(index) {
      paused = false;
      stop();
      sequence = sequences[index];
      sprite = null;
      status.textContent = '';
      stage.hidden = true;
      controls.hidden = true;
      frameText.hidden = true;
      if (!sequence) return;
      caption.textContent = sequence.label;
      stage.setAttribute('aria-label', `${sequence.label}, quadros do cliente 15.25`);

      const loading = ++loadNumber;
      const image = new Image();
      const unavailable = () => {
        if (loading === loadNumber) status.textContent = 'Arquivo original indisponível nesta cópia do guia.';
      };
      image.addEventListener('error', unavailable, {once: true});
      image.addEventListener('load', () => {
        if (loading !== loadNumber) return;
        const columns = sequence.columns || sequence.frameCount;
        const rows = Math.ceil(sequence.frameCount / columns);
        if (!context || image.naturalWidth < columns * sequence.width || image.naturalHeight < rows * sequence.height) {
          unavailable();
          return;
        }
        sprite = image;
        frame = Math.min(Math.max(sequence.poster || 0, 0), sequence.frameCount - 1);
        canvas.width = sequence.width;
        canvas.height = sequence.height;
        context.imageSmoothingEnabled = false;
        stage.hidden = false;
        draw();
        updateControls();
      }, {once: true});
      image.src = sequence.src;
    }

    function set(records, {empty: emptyMessage = ''} = {}) {
      loadNumber += 1;
      sequences = records.filter(record => record.src && record.width > 0 && record.height > 0 && record.frameCount > 0);
      body.hidden = !sequences.length;
      empty.hidden = !!sequences.length || !emptyMessage;
      empty.textContent = emptyMessage;
      choicePanel.hidden = sequences.length < 2;
      choice.replaceChildren(...sequences.map((record, index) => new Option(record.label, index)));
      selectSequence(0);
    }

    choice.addEventListener('change', () => selectSequence(Number(choice.value)));
    play.addEventListener('click', () => {
      if (!sprite || reduceMotion.matches) return;
      if (playbackTimer !== undefined) {
        paused = true;
        stop();
        status.textContent = 'Animação do sprite pausada.';
        return;
      }
      if (!paused || frame + 1 >= sequence.frameCount) frame = 0;
      paused = false;
      draw();
      advancePlayback();
      updateControls();
      status.textContent = 'Reproduzindo os quadros do sprite.';
    });
    step.addEventListener('click', () => {
      if (!sprite) return;
      paused = false;
      stop();
      frame = (frame + 1) % sequence.frameCount;
      draw();
      status.textContent = frameText.textContent;
    });
    reduceMotion.addEventListener('change', () => {
      if (reduceMotion.matches) stop();
      updateControls();
    });
    document.addEventListener('visibilitychange', () => {
      if (document.hidden && playbackTimer !== undefined) {
        paused = true;
        stop();
        status.textContent = 'Animação do sprite pausada.';
      }
    });

    return {set};
  }

  function thumbnail(sequence, rect) {
    const canvas = document.createElement('canvas');
    canvas.className = 'native-thumbnail';
    canvas.setAttribute('aria-hidden', 'true');
    canvas.width = sequence.width;
    canvas.height = sequence.height;
    const [x, y] = rect || [0, 0];
    const sprite = new Image();
    sprite.src = sequence.src;
    sprite.decode().then(() => {
      canvas.getContext('2d').drawImage(sprite, x, y, sequence.width, sequence.height,
        0, 0, sequence.width, sequence.height);
    }).catch(() => { canvas.hidden = true; });
    return canvas;
  }

  // A packed catalog names its sheets and addresses each frame as [sheet, x, y, width, height].
  function crop(catalog, rect) {
    const [sheet, x, y, width, height] = rect;
    const canvas = thumbnail({src: catalog.sheets[sheet], width, height}, [x, y]);
    canvas.classList.remove('native-thumbnail');
    return canvas;
  }

  window.canaryGuideNativeMedia = {create, thumbnail, crop};
})();
