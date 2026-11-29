const SVG_NS = "http://www.w3.org/2000/svg";
const PLOT = { left: 72, top: 28, right: 754, bottom: 372 };
const COORDINATE_FORMAT = new Intl.NumberFormat("pt-BR", { useGrouping: false });
const CLOCK_FORMAT = new Intl.DateTimeFormat("pt-BR", {
	timeStyle: "medium",
	timeZone: "America/Sao_Paulo",
});
const SOURCE_LABELS = {
	brain_samples: "Amostras do Brain",
	brain_poll: "Posições observadas pelo Brain",
	brain_last: "Última posição do Brain",
	world_map_history: "Posições salvas do mapa",
	world_map_samples: "Posições salvas do mapa",
	world_map: "Posições salvas do mapa",
	archive: "Gravação arquivada",
	unavailable: "Trajetória indisponível",
};
const EVENT_LABELS = {
	hunt: "Caça",
	retreat: "Retirada",
	resupply: "Reabastecimento",
	target: "Escolha de alvo",
	follow: "Acompanhamento",
	hold: "Espera",
	decision: "Decisão",
	proposal: "Proposta",
	intent: "Ação enviada",
	outcome: "Resultado do servidor",
	request: "Chamada ao modelo",
	operator: "Supervisão",
	lifecycle: "Ciclo de vida",
	gap: "Lacuna de observação",
};
const OUTCOME_LABELS = {
	accepted: "Aceita",
	cancelled: "Cancelada",
	completed: "Concluída",
	expired: "Expirada",
	failed: "Falhou",
	rejected: "Recusada",
	running: "Em execução",
};

function svgElement(name, attributes = {}, text = "") {
	const element = document.createElementNS(SVG_NS, name);
	for (const [key, value] of Object.entries(attributes)) {
		element.setAttribute(key, String(value));
	}
	if (text) element.textContent = text;
	return element;
}

function elapsedLabel(seconds) {
	const whole = Math.max(0, Math.floor(seconds));
	const hours = Math.floor(whole / 3600);
	const minutes = Math.floor((whole % 3600) / 60);
	const padded = (value) => String(value).padStart(2, "0");
	return [hours ? padded(hours) : null, padded(minutes), padded(whole % 60)]
		.filter((value) => value !== null)
		.join(":");
}

function clockLabel(at) {
	if (at >= 1e9 && at <= 8.64e12) return CLOCK_FORMAT.format(at * 1000);
	return elapsedLabel(at);
}

function normalizePoints(raw) {
	const points = new Map();
	for (const point of raw ?? []) {
		if (
			Number.isFinite(point?.at) &&
			point.at >= 0 &&
			Array.isArray(point.position) &&
			point.position.length === 3 &&
			point.position.every((value, index) =>
				Number.isInteger(value) && value >= 0 && value <= (index === 2 ? 15 : 65535)
			)
		) {
			points.set(point.at, {
				at: point.at,
				position: [...point.position],
				breakBefore: point.break_before === true,
			});
		}
	}
	return [...points.values()].sort((a, b) => a.at - b.at);
}

function upperBound(values, target) {
	let low = 0;
	let high = values.length;
	while (low < high) {
		const middle = Math.floor((low + high) / 2);
		if (values[middle] <= target) low = middle + 1;
		else high = middle;
	}
	return low;
}

function floorSegments(points, floor, gaps, maxGap) {
	const segments = [];
	let previous = null;
	let segment = null;
	for (const [index, point] of points.entries()) {
		const [x, y, z] = point.position;
		if (z !== floor) {
			previous = null;
			continue;
		}
		const jump = previous && Math.max(Math.abs(x - previous.x), Math.abs(y - previous.y)) > 64;
		const gapIndex = previous ? upperBound(gaps, previous.at) : 0;
		const interrupted = previous && (
			point.at - previous.at > maxGap || gaps[gapIndex] <= point.at
		);
		if (!previous || jump || interrupted || point.breakBefore) {
			segment = [];
			segments.push(segment);
		}
		previous = { x, y, index, at: point.at };
		segment.push(previous);
	}
	return segments;
}

function projection(segments) {
	let minimumX = Infinity;
	let minimumY = Infinity;
	let maximumX = -Infinity;
	let maximumY = -Infinity;
	for (const segment of segments) {
		for (const point of segment) {
			minimumX = Math.min(minimumX, point.x);
			minimumY = Math.min(minimumY, point.y);
			maximumX = Math.max(maximumX, point.x);
			maximumY = Math.max(maximumY, point.y);
		}
	}
	const width = PLOT.right - PLOT.left;
	const height = PLOT.bottom - PLOT.top;
	const scale = Math.min(
		width * 0.85 / Math.max(12, maximumX - minimumX),
		height * 0.85 / Math.max(12, maximumY - minimumY),
	);
	const left = (minimumX + maximumX - width / scale) / 2;
	const top = (minimumY + maximumY - height / scale) / 2;
	return {
		left,
		top,
		right: left + width / scale,
		bottom: top + height / scale,
		x: (value) => PLOT.left + (value - left) * scale,
		y: (value) => PLOT.top + (value - top) * scale,
	};
}

function ticks(start, end) {
	const interval = Math.max(1, (end - start) / 7);
	const magnitude = 10 ** Math.floor(Math.log10(interval));
	const step = [1, 2, 5, 10].map((n) => n * magnitude).find((n) => n >= interval);
	const values = [];
	for (let tick = Math.ceil(start / step) * step; tick <= end; tick += step) {
		values.push(tick);
	}
	return values;
}

function renderGrid(chart) {
	const grid = svgElement("g", { class: "track-grid", "aria-hidden": "true" });
	const axis = svgElement("g", {
		class: "track-axis",
		fill: "#c1b39d",
		"font-size": 12,
		"font-family": "ui-monospace, Consolas, monospace",
		"aria-hidden": "true",
	});
	function line(x1, y1, x2, y2, stroke = "#3e3a2c") {
		grid.append(svgElement("line", { x1, y1, x2, y2, stroke }));
	}
	for (const tick of ticks(chart.left, chart.right)) {
		const x = chart.x(tick);
		line(x, PLOT.top, x, PLOT.bottom);
		axis.append(svgElement("text", { x, y: PLOT.bottom + 24, "text-anchor": "middle" }, COORDINATE_FORMAT.format(tick)));
	}
	for (const tick of ticks(chart.top, chart.bottom)) {
		const y = chart.y(tick);
		line(PLOT.left, y, PLOT.right, y);
		axis.append(svgElement("text", { x: PLOT.left - 10, y: y + 4, "text-anchor": "end" }, COORDINATE_FORMAT.format(tick)));
	}
	line(PLOT.left, PLOT.top, PLOT.left, PLOT.bottom, "#8f7b59");
	line(PLOT.left, PLOT.bottom, PLOT.right, PLOT.bottom, "#8f7b59");
	axis.append(
		svgElement("text", { x: PLOT.left, y: 16 }, "Y"),
		svgElement("text", { x: PLOT.right, y: 412, "text-anchor": "end" }, "X"),
	);
	return [grid, axis];
}

function trackPath(segments, stopIndex = Infinity) {
	const paths = [];
	for (const segment of segments) {
		if (segment[0].index > stopIndex) break;
		const points = [];
		for (const point of segment) {
			if (point.index > stopIndex) break;
			points.push(`${point.x.toFixed(2)} ${point.y.toFixed(2)}`);
		}
		if (points.length > 1) paths.push(`M${points.join("L")}`);
	}
	return paths.join("");
}

export function createTrackView(root) {
	const byId = (id) => root.querySelector(`#track-${id}`);
	const map = byId("map");
	const floor = byId("floor");
	const position = byId("position");
	const seek = byId("seek");
	const speed = byId("speed");
	const time = byId("time");
	const play = byId("play");
	const reset = byId("stop");
	const previous = byId("prev");
	const next = byId("next");
	const timeline = byId("events");
	const provenance = byId("provenance") ?? byId("source");
	const listeners = new AbortController();
	const svg = map.namespaceURI === SVG_NS ? map : svgElement("svg");
	svg.setAttribute("viewBox", "0 0 780 420");
	svg.setAttribute("role", "img");
	if (svg !== map) map.replaceChildren(svg);

	let points = [];
	let times = [];
	let gaps = [];
	let events = [];
	let source = "unavailable";
	let identifier;
	let at = 0;
	let frame = null;
	let lastFrame = null;
	let scene = null;
	let drawnIndex = -1;
	let floorKey;
	let timelineKey;
	const from = () => times[0] ?? 0;
	const until = () => times.at(-1) ?? 0;
	const duration = () => until() - from();
	const currentIndex = () => Math.max(0, upperBound(times, at) - 1);
	const setText = (element, value) => {
		if (element && element.textContent !== value) element.textContent = value;
	};

	function renderScene(selectedFloor) {
		const gapLimit = source.startsWith("world_map") ? 180 : 30;
		const segments = floorSegments(points, selectedFloor, gaps, gapLimit);
		if (!segments.length) {
			svg.setAttribute("aria-label", "Sem coordenadas para exibir");
			svg.replaceChildren(svgElement("text", {
				x: 390,
				y: 210,
				"text-anchor": "middle",
				fill: "#c1b39d",
				"font-size": 16,
			}, "Sem coordenadas para este andar."));
			scene = null;
			return;
		}
		const chart = projection(segments);
		const paths = segments.map((segment) => segment.map((point) => ({
			index: point.index,
			x: chart.x(point.x),
			y: chart.y(point.y),
		})));
		const route = svgElement("path", {
			class: "track-route",
			d: trackPath(paths),
			fill: "none",
			stroke: "#927447",
			"stroke-width": 1.5,
			"stroke-linejoin": "round",
		});
		const progress = svgElement("path", {
			class: "track-progress",
			fill: "none",
			stroke: "#e8bc78",
			"stroke-width": 2,
			"stroke-linejoin": "round",
			"stroke-linecap": "round",
		});
		const cursor = svgElement("circle", {
			class: "track-cursor",
			r: 5.5,
			fill: "#9ccc9c",
			stroke: "#d8f1cf",
			"stroke-width": 1.5,
		});
		const markers = svgElement("g", { fill: "#d0a968", "aria-hidden": "true" });
		const locationCount = paths.reduce((sum, segment) => sum + segment.length, 0);
		for (const segment of paths) {
			const marked = locationCount <= 85 ? segment : [segment[0], segment.at(-1)];
			for (const p of marked) markers.append(svgElement("circle", { cx: p.x, cy: p.y, r: 2.4 }));
		}
		svg.setAttribute("aria-label", `Trajetória por coordenadas no andar ${selectedFloor}, ${locationCount} amostras. Linhas interrompidas indicam saltos ou lacunas.`);
		svg.replaceChildren(...renderGrid(chart), route, markers, progress, cursor);
		scene = { selectedFloor, chart, paths, progress, cursor };
		drawnIndex = -1;
	}

	function paint() {
		const index = currentIndex();
		const point = points[index];
		const selectedFloor = floor.value === "auto" ? point?.position[2] : Number(floor.value);
		if (!scene || scene.selectedFloor !== selectedFloor) renderScene(selectedFloor);
		if (scene && point && drawnIndex !== index) {
			const [x, y, z] = point.position;
			scene.progress.setAttribute("d", trackPath(scene.paths, index));
			scene.cursor.setAttribute("visibility", z === selectedFloor ? "visible" : "hidden");
			if (z === selectedFloor) {
				scene.cursor.setAttribute("cx", scene.chart.x(x).toFixed(2));
				scene.cursor.setAttribute("cy", scene.chart.y(y).toFixed(2));
			}
			drawnIndex = index;
		}
		const offset = Math.max(0, at - from());
		const clock = `${elapsedLabel(offset)} / ${elapsedLabel(duration())}`;
		seek.value = String(offset);
		if (seek.getAttribute("aria-valuetext") !== clock) seek.setAttribute("aria-valuetext", clock);
		setText(time, clock);
		setText(position, point
			? `X ${point.position[0]} · Y ${point.position[1]} · Andar ${point.position[2]} · Amostra ${index + 1} de ${points.length}`
			: "Nenhuma posição registrada.");
		if (previous) previous.disabled = index === 0;
		if (next) next.disabled = index >= points.length - 1;
	}

	function playLabel(label) {
		play.setAttribute("aria-label", label);
		setText(play.querySelector("[data-label]") ?? play, label);
	}

	function stop() {
		if (frame !== null) cancelAnimationFrame(frame);
		frame = null;
		lastFrame = null;
		playLabel("Reproduzir");
	}

	function advance(stamp) {
		if (lastFrame !== null) {
			const rate = Number(speed.value) || 1;
			at = Math.min(until(), at + (stamp - lastFrame) * rate / 1000);
		}
		lastFrame = stamp;
		paint();
		if (at < until()) frame = requestAnimationFrame(advance);
		else stop();
	}

	function jump(value) {
		stop();
		at = Math.min(until(), Math.max(from(), value));
		paint();
	}

	function renderEvents() {
		if (!timeline) return;
		const key = JSON.stringify(events.map(({ at, title, detail }) => [at, title, detail, at >= from() && at <= until() && points.length > 0]));
		if (key === timelineKey) return;
		timelineKey = key;
		const rows = [];
		for (const event of events) {
			const row = document.createElement("li");
			row.className = "track-event";
			const button = document.createElement("button");
			button.type = "button";
			button.className = "track-event-button";
			button.disabled = !points.length || event.at < from() || event.at > until();
			button.addEventListener("click", () => jump(event.at));
			const stamp = document.createElement("time");
			stamp.textContent = clockLabel(event.at);
			const copy = document.createElement("span");
			copy.className = "track-event-copy";
			const title = document.createElement("strong");
			title.textContent = event.title;
			copy.append(title);
			if (event.detail) {
				const description = document.createElement("span");
				description.textContent = event.detail;
				copy.append(description);
			}
			button.append(stamp, copy);
			row.append(button);
			rows.push(row);
		}
		if (!rows.length) {
			const empty = document.createElement("li");
			empty.className = "empty";
			empty.textContent = "Nenhum evento registrado neste intervalo.";
			rows.push(empty);
		}
		timeline.replaceChildren(...rows);
	}

	function setTrack(track) {
		const key = track.key ?? track.bot;
		const same = key != null && identifier === key && source === track.source;
		const followLatest = at >= until() && frame === null;
		if (!same) stop();
		identifier = key;
		source = track.source ?? "unavailable";
		points = normalizePoints(track.points);
		times = points.map((point) => point.at);
		gaps = (track.gaps ?? []).filter(Number.isFinite).sort((a, b) => a - b);
		at = same && !followLatest ? Math.min(until(), Math.max(from(), at)) : until();
		const previousFloor = same ? floor.value : "auto";
		const floors = [...new Set(points.map((point) => point.position[2]))].sort((a, b) => a - b);
		if (floors.join(",") !== floorKey) {
			floorKey = floors.join(",");
			floor.replaceChildren(new Option("Acompanhar percurso", "auto"), ...floors.map((z) => new Option(`Andar ${z}`, z)));
		}
		floor.value = floors.includes(Number(previousFloor)) ? previousFloor : "auto";
		floor.disabled = floors.length === 0;
		seek.min = "0";
		seek.max = String(duration() || 1);
		seek.step = String(Math.min(duration() || 1, duration() >= 120 ? 1 : 0.1));
		seek.disabled = duration() === 0;
		play.disabled = seek.disabled;
		if (reset) reset.disabled = seek.disabled;
		if (speed) speed.disabled = seek.disabled;
		if (provenance && provenance.tagName !== "SELECT") {
			setText(provenance, SOURCE_LABELS[source] ?? "Trajetória observada");
		}
		scene = null;
		paint();
		renderEvents();
	}

	function setEvents(items) {
		events = (items ?? []).flatMap((event) => {
			const at = event?.at ?? event?.started;
			if (!Number.isFinite(at) || at < 0) return [];
			const action = event.action ?? event.candidate?.split(":")[0];
			return [{
				at,
				title: event.title ?? event.label ?? EVENT_LABELS[action ?? event.kind] ?? "Evento registrado",
				detail: event.detail ?? OUTCOME_LABELS[event.status] ?? "",
			}];
		}).sort((a, b) => a.at - b.at).slice(-100);
		renderEvents();
	}

	const on = (element, name, fn) => element?.addEventListener(name, fn, { signal: listeners.signal });
	on(floor, "change", paint);
	on(seek, "input", () => jump(from() + Number(seek.value)));
	on(reset, "click", () => jump(from()));
	on(previous, "click", () => jump(times[Math.max(0, currentIndex() - 1)] ?? from()));
	on(next, "click", () => jump(times[currentIndex() + 1] ?? until()));
	on(play, "click", () => {
		if (frame !== null) {
			stop();
			return;
		}
		if (!duration()) return;
		if (at >= until()) at = from();
		playLabel("Pausar");
		paint();
		frame = requestAnimationFrame(advance);
	});

	setTrack({ points: [], source: "unavailable" });
	return {
		setTrack,
		setEvents,
		stop,
		destroy() {
			stop();
			listeners.abort();
			if (timeline) timeline.replaceChildren();
		},
	};
}
