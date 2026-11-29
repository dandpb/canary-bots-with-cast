const PNG = "image/png";
const WIDTH = 1200;
const EDGE = 64;
const CONTENT_WIDTH = WIDTH - 2 * EDGE;
const MAX_EVIDENCE = 6;
const COLORS = {
	background: "#141713",
	panel: "#22261d",
	panelRaised: "#292d22",
	line: "#62523b",
	divider: "#464636",
	ink: "#f1e7cd",
	muted: "#c9c1ad",
	bronze: "#d7af73",
	sage: "#a6c5a5",
	meter: "#403e30",
};
const FONTS = {
	brand: "bold 23px Georgia, serif",
	title: "bold 47px Georgia, serif",
	heading: "bold 28px Georgia, serif",
	body: "21px 'Segoe UI', sans-serif",
	caption: "17px 'Segoe UI', sans-serif",
	row: "18px 'Segoe UI', sans-serif",
	score: "bold 52px Consolas, monospace",
	percent: "bold 20px Consolas, monospace",
};
const ptNumber = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 1 });

function stringValue(value, fallback = "") {
	return typeof value === "string" ? value.trim() || fallback : fallback;
}

function scoreValue(value) {
	return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : null;
}

function scoreLabel(value) {
	return value === null ? "—" : `${ptNumber.format(value)}/100`;
}

function wrap(ctx, value, font, width) {
	ctx.font = font;
	const lines = [];
	for (const paragraph of value.split(/\r?\n/u)) {
		let line = "";
		for (const word of paragraph.trim().split(/\s+/u).filter(Boolean)) {
			const candidate = line ? `${line} ${word}` : word;
			if (ctx.measureText(candidate).width <= width) {
				line = candidate;
				continue;
			}
			if (line) lines.push(line);
			line = "";
			for (const character of word.normalize("NFC")) {
				if (line && ctx.measureText(line + character).width > width) {
					lines.push(line);
					line = "";
				}
				line += character;
			}
		}
		if (line) lines.push(line);
	}
	return lines;
}

function label(ctx, value, x, y, font, color, align = "left") {
	ctx.font = font;
	ctx.fillStyle = color;
	ctx.textAlign = align;
	ctx.fillText(value, x, y);
}

function linesAt(ctx, lines, x, y, step, font, color, align) {
	lines.forEach((line, index) => label(ctx, line, x, y + index * step, font, color, align));
}

function box(ctx, x, y, width, height, radius, fill, stroke) {
	ctx.beginPath();
	ctx.roundRect(x, y, width, height, radius);
	if (fill) {
		ctx.fillStyle = fill;
		ctx.fill();
	}
	if (stroke) {
		ctx.strokeStyle = stroke;
		ctx.lineWidth = 1;
		ctx.stroke();
	}
}

function line(ctx, x1, y1, x2, y2, color) {
	ctx.beginPath();
	ctx.moveTo(x1, y1);
	ctx.lineTo(x2, y2);
	ctx.strokeStyle = color;
	ctx.lineWidth = 1;
	ctx.stroke();
}

function compass(ctx, x, y) {
	ctx.beginPath();
	ctx.arc(x, y, 20, 0, Math.PI * 2);
	ctx.strokeStyle = COLORS.line;
	ctx.lineWidth = 1;
	ctx.stroke();
	ctx.beginPath();
	ctx.moveTo(x, y - 15);
	ctx.lineTo(x + 4, y - 4);
	ctx.lineTo(x + 15, y);
	ctx.lineTo(x + 4, y + 4);
	ctx.lineTo(x, y + 15);
	ctx.lineTo(x - 4, y + 4);
	ctx.lineTo(x - 15, y);
	ctx.lineTo(x - 4, y - 4);
	ctx.closePath();
	ctx.fillStyle = COLORS.bronze;
	ctx.fill();
}

function meter(ctx, x, y, width, height, score, color) {
	box(ctx, x, y, width, height, height / 2, COLORS.meter);
	if (score === null) return;
	const amount = score * width / 100;
	if (amount > 0) box(ctx, x, y, amount, height, height / 2, color);
	ctx.beginPath();
	ctx.arc(x + Math.max(3, amount - 2), y + height / 2, 3.25, 0, Math.PI * 2);
	ctx.fillStyle = color;
	ctx.fill();
}

function measure(ctx, model) {
	const contextWidth = 372;
	const resultX = EDGE + contextWidth + 18;
	const resultWidth = WIDTH - EDGE - resultX;
	const title = wrap(ctx, stringValue(model.title, "Lição do Brain"), FONTS.title, CONTENT_WIDTH);
	const bot = wrap(ctx, stringValue(model.bot, "Bot"), FONTS.body, CONTENT_WIDTH);
	const updated = wrap(ctx, `Política atualizada em ${stringValue(model.updated, "—")}`, FONTS.caption, 390);
	const samples = wrap(ctx, stringValue(model.samples, "Amostras indisponíveis"), FONTS.body, resultWidth - 258);
	const context = (Array.isArray(model.context) ? model.context : [])
		.map((value) => stringValue(value))
		.filter(Boolean)
		.map((value) => wrap(ctx, value, FONTS.body, contextWidth - 74));
	if (!context.length) context.push(["Sem contexto registrado."]);
	const contextHeight = context.reduce((sum, group) => sum + group.length * 27 + 10, 0);
	const evidence = (Array.isArray(model.evidence) ? model.evidence : [])
		.slice(0, MAX_EVIDENCE)
		.map((record) => {
			const name = wrap(ctx, stringValue(record?.label, "Observação"), FONTS.row, 305);
			const date = wrap(ctx, stringValue(record?.date, "Data indisponível"), FONTS.caption, 195);
			return { name, date, score: scoreValue(record?.score), height: Math.max(43, Math.max(name.length, date.length) * 22 + 15) };
		});
	const effect = wrap(ctx, stringValue(model.effect, "Sem efeito registrado."), FONTS.body, CONTENT_WIDTH - 66);
	const headerLineY = 106 + Math.max(0, updated.length - 1) * 22;
	const titleY = headerLineY + 45;
	const botY = titleY + (title.length - 1) * 55 + 35;
	const summaryY = botY + (bot.length - 1) * 28 + 32;
	const summaryHeight = Math.max(157, 75 + contextHeight, 121 + samples.length * 25);
	const evidenceY = summaryY + summaryHeight + 18;
	const evidenceHeight = 65 + Math.max(45, evidence.reduce((sum, entry) => sum + entry.height, 0));
	const effectY = evidenceY + evidenceHeight + 18;
	const effectHeight = 65 + effect.length * 28;
	return {
		title, bot, updated, samples, context, evidence, effect, headerLineY, titleY, botY, summaryY,
		summaryHeight, contextWidth, resultX, resultWidth, evidenceY, evidenceHeight,
		effectY, effectHeight, height: Math.max(792, effectY + effectHeight + 61),
	};
}

function draw(ctx, model, layout) {
	const background = ctx.createLinearGradient(0, 0, WIDTH, layout.height);
	background.addColorStop(0, "#252b20");
	background.addColorStop(0.52, COLORS.background);
	background.addColorStop(1, "#181d16");
	ctx.fillStyle = background;
	ctx.fillRect(0, 0, WIDTH, layout.height);
	box(ctx, 21.5, 21.5, WIDTH - 43, layout.height - 43, 10, null, COLORS.line);
	box(ctx, 29.5, 29.5, WIDTH - 59, layout.height - 59, 7, null, COLORS.divider);

	compass(ctx, EDGE + 21, 74);
	label(ctx, "Observatório Canary", EDGE + 53, 81, FONTS.brand, COLORS.ink);
	linesAt(ctx, layout.updated, WIDTH - EDGE, 80, 22, FONTS.caption, COLORS.muted, "right");
	line(ctx, EDGE, layout.headerLineY, WIDTH - EDGE, layout.headerLineY, COLORS.line);
	linesAt(ctx, layout.title, EDGE, layout.titleY, 55, FONTS.title, COLORS.ink);
	linesAt(ctx, layout.bot, EDGE, layout.botY, 28, FONTS.body, COLORS.muted);

	const top = layout.summaryY;
	box(ctx, EDGE, top, layout.contextWidth, layout.summaryHeight, 8, COLORS.panel, COLORS.line);
	label(ctx, "Contexto", EDGE + 25, top + 42, FONTS.heading, COLORS.ink);
	let contextY = top + 76;
	for (const group of layout.context) {
		line(ctx, EDGE + 25, contextY - 7, EDGE + 37, contextY - 7, COLORS.bronze);
		linesAt(ctx, group, EDGE + 48, contextY, 27, FONTS.body, COLORS.muted);
		contextY += group.length * 27 + 10;
	}

	const { resultX, resultWidth } = layout;
	box(ctx, resultX, top, resultWidth, layout.summaryHeight, 8, COLORS.panel, COLORS.line);
	label(ctx, "Resultado observado", resultX + 25, top + 42, FONTS.heading, COLORS.ink);
	const score = scoreValue(model.score);
	label(ctx, scoreLabel(score), resultX + 25, top + 101, FONTS.score, COLORS.bronze);
	line(ctx, resultX + 217, top + 65, resultX + 217, top + 103, COLORS.divider);
	linesAt(ctx, layout.samples, resultX + 244, top + 91, 25, FONTS.body, COLORS.muted);
	meter(ctx, resultX + 25, top + layout.summaryHeight - 33, resultWidth - 50, 7, score, COLORS.bronze);

	const evidenceY = layout.evidenceY;
	box(ctx, EDGE, evidenceY, CONTENT_WIDTH, layout.evidenceHeight, 8, COLORS.panel, COLORS.line);
	label(ctx, "Evidências recentes", EDGE + 25, evidenceY + 42, FONTS.heading, COLORS.ink);
	const count = Number.isSafeInteger(model.evidenceCount) && model.evidenceCount >= 0
		? model.evidenceCount
		: layout.evidence.length;
	const retained = count > layout.evidence.length && layout.evidence.length > 0
		? `${ptNumber.format(layout.evidence.length)} de ${ptNumber.format(count)} evidências`
		: `${ptNumber.format(count)} ${count === 1 ? "evidência mantida" : "evidências mantidas"}`;
	label(ctx, retained, WIDTH - EDGE - 25, evidenceY + 40, FONTS.caption, COLORS.muted, "right");
	if (!layout.evidence.length) {
		label(ctx, "Sem evidências recentes disponíveis.", EDGE + 25, evidenceY + 77, FONTS.row, COLORS.muted);
	}
	let rowY = evidenceY + 56;
	for (const entry of layout.evidence) {
		line(ctx, EDGE + 25, rowY, WIDTH - EDGE - 25, rowY, COLORS.divider);
		linesAt(ctx, entry.name, EDGE + 25, rowY + 25, 22, FONTS.row, COLORS.ink);
		linesAt(ctx, entry.date, EDGE + 345, rowY + 25, 22, FONTS.caption, COLORS.muted);
		meter(ctx, EDGE + 566, rowY + 17, CONTENT_WIDTH - 670, 7, entry.score, COLORS.sage);
		label(ctx, scoreLabel(entry.score), WIDTH - EDGE - 25, rowY + 27, FONTS.percent, COLORS.sage, "right");
		rowY += entry.height;
	}

	const effectY = layout.effectY;
	box(ctx, EDGE, effectY, CONTENT_WIDTH, layout.effectHeight, 8, COLORS.panelRaised, COLORS.line);
	box(ctx, EDGE + 15, effectY + 22, 3, layout.effectHeight - 44, 1.5, COLORS.bronze);
	label(ctx, "Efeito no comportamento", EDGE + 32, effectY + 40, FONTS.heading, COLORS.ink);
	linesAt(ctx, layout.effect, EDGE + 32, effectY + 71, 28, FONTS.body, COLORS.muted);
}

export async function createLessonImage(model) {
	const canvas = document.createElement("canvas");
	const ctx = canvas.getContext("2d");
	if (!ctx) throw new Error("O navegador não conseguiu preparar a ilustração.");
	const layout = measure(ctx, model);
	canvas.width = WIDTH;
	canvas.height = layout.height;
	draw(ctx, model, layout);
	return new Promise((resolve, reject) => {
		canvas.toBlob((blob) => {
			if (blob?.type === PNG && blob.size > 0) resolve(blob);
			else reject(new Error("O navegador não conseguiu exportar a ilustração."));
		}, PNG);
	});
}
