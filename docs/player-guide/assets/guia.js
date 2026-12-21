'use strict';

const checklist = [...document.querySelectorAll('#mochila-lista input')];
const checklistProgress = document.querySelector('#mochila-progresso');
const checklistStatus = document.querySelector('#mochila-status');
const checklistStorageKey = 'canary-player-guide-backpack';

function updateBackpack(save) {
  const selected = checklist.filter(input => input.checked).map(input => input.dataset.check);
  checklistProgress.value = selected.length;
  checklistStatus.textContent = `${selected.length} de ${checklist.length} itens`;
  if (save) {
    try {
      localStorage.setItem(checklistStorageKey, JSON.stringify(selected));
    } catch {
      // The checklist remains usable when local storage is unavailable.
    }
  }
}

try {
  const savedSelection = JSON.parse(localStorage.getItem(checklistStorageKey));
  if (Array.isArray(savedSelection)) {
    checklist.forEach(input => { input.checked = savedSelection.includes(input.dataset.check); });
  }
} catch {
  // Start from the visible checklist when saved state is unavailable.
}
updateBackpack(false);
checklist.forEach(input => input.addEventListener('change', () => updateBackpack(true)));
document.querySelector('#mochila-reset').addEventListener('click', () => {
  checklist.forEach(input => { input.checked = false; });
  updateBackpack(true);
});

const copyStatus = document.querySelector('#comando-status');
document.querySelectorAll('[data-copy]').forEach(button => {
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(button.dataset.copy);
      copyStatus.textContent = `Copiado: ${button.dataset.copy}`;
    } catch {
      const code = button.closest('.command').querySelector('code');
      const selection = window.getSelection();
      const range = document.createRange();
      range.selectNodeContents(code);
      selection.removeAllRanges();
      selection.addRange(range);
      copyStatus.textContent = 'Texto selecionado. Use Ctrl+C ou a opção Copiar do navegador.';
    }
  });
});

const calculator = document.querySelector('#market-calculator');
const quantity = document.querySelector('#market-qty');
const price = document.querySelector('#market-price');
const saleTotal = document.querySelector('#market-total');
const listingFee = document.querySelector('#market-fee');
const saleNet = document.querySelector('#market-net');
const marketNotice = document.querySelector('#market-notice');
const formatGold = new Intl.NumberFormat('pt-BR');

function updateEstimate() {
  if (!quantity.value || !price.value || !quantity.validity.valid || !price.validity.valid) {
    saleTotal.textContent = '—';
    listingFee.textContent = '—';
    saleNet.textContent = '—';
    marketNotice.textContent = 'Informe unidades e preço em números inteiros positivos, dentro dos limites dos campos.';
    return;
  }
  const total = quantity.valueAsNumber * price.valueAsNumber;
  const fee = Math.min(1_000_000, Math.max(20, Math.floor(total * 2 / 100)));
  saleTotal.textContent = `${formatGold.format(total)} gp`;
  listingFee.textContent = `${formatGold.format(fee)} gp`;
  saleNet.textContent = `${formatGold.format(total - fee)} gp`;
  marketNotice.textContent = total < fee
    ? 'Com esse preço, a taxa é maior que o valor da venda.'
    : 'Confira os valores na tela de confirmação do cliente.';
}

calculator.addEventListener('submit', event => event.preventDefault());
calculator.addEventListener('input', updateEstimate);
updateEstimate();

const spellFilters = document.querySelector('#spell-filters');
const spellSearch = document.querySelector('#spell-search');
const spellVocation = document.querySelector('#spell-vocation');
const spellLevel = document.querySelector('#spell-level');
const spellCategory = document.querySelector('#spell-category');
const spellCount = document.querySelector('#spell-count');
const spellTable = document.querySelector('.spell-table-scroll');
const spellRows = [...document.querySelectorAll('#spell-rows tr')];

function normalizeSpellSearch(text) {
  return text.normalize('NFD').replace(/\p{Mark}/gu, '').toLowerCase().trim();
}

const spellRecords = spellRows.map(row => ({
  row,
  level: Number(row.dataset.level),
  vocations: row.dataset.vocations.split(' '),
  category: row.dataset.category,
  search: normalizeSpellSearch(row.querySelector('th').textContent),
}));

function filterSpells() {
  const query = normalizeSpellSearch(spellSearch.value);
  const vocation = spellVocation.value;
  const level = spellLevel.value && spellLevel.validity.valid ? spellLevel.valueAsNumber : Infinity;
  const category = spellCategory.value;
  let visible = 0;
  for (const spell of spellRecords) {
    const matches = spell.level <= level && spell.search.includes(query)
      && (!category || spell.category === category)
      && (!vocation || spell.vocations.includes('all') || spell.vocations.includes(vocation));
    spell.row.hidden = !matches;
    visible += Number(matches);
  }
  spellCount.textContent = visible
    ? `${visible} ${visible === 1 ? 'magia encontrada' : 'magias encontradas'}`
    : 'Nenhuma magia com esses filtros.';
  spellTable.scrollTop = 0;
}

let spellFilterTimer;
spellFilters.addEventListener('input', () => {
  clearTimeout(spellFilterTimer);
  spellFilterTimer = setTimeout(filterSpells, 180);
});
spellFilters.addEventListener('submit', event => {
  event.preventDefault();
  filterSpells();
});
spellFilters.addEventListener('reset', () => setTimeout(filterSpells, 0));
document.querySelectorAll('[data-spell-vocation]').forEach(link => {
  const nativeItems = window.canaryGuideNativeItems;
  const rect = nativeItems?.vocations?.[link.dataset.spellVocation];
  if (rect && window.canaryGuideNativeMedia) {
    const avatar = window.canaryGuideNativeMedia.crop(nativeItems, rect);
    avatar.classList.add('vocation-avatar');
    link.closest('article').querySelector('h3').prepend(avatar);
  } else if (document.documentElement.dataset.vocationSprites) {
    const avatar = document.createElement('img');
    avatar.className = 'vocation-avatar';
    avatar.alt = '';
    avatar.loading = 'lazy';
    avatar.src = `${document.documentElement.dataset.vocationSprites}${link.dataset.spellVocation}.png`;
    avatar.addEventListener('error', () => { avatar.hidden = true; }, { once: true });
    link.closest('article').querySelector('h3').prepend(avatar);
  }
  link.addEventListener('click', () => {
    spellFilters.reset();
    spellVocation.value = link.dataset.spellVocation;
    filterSpells();
  });
});
filterSpells();
