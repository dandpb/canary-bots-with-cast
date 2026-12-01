<?php

$path = '/var/www/html/system/src/CreateCharacter.php';
$source = file_get_contents($path);
$original = "\t\t\$player->setTownId(\$town);";
$replacement = <<<'PHP'
		// MyAAC keeps position zero so the game places a new character in its town temple.
		if ($vocation === 9 && getenv('CANARY_ENABLE_MONK_CREATION') === '1') {
			$town = $playerSample->getTownId();
		}
		$player->setTownId($town);
PHP;

$originalCount = substr_count($source, $original);
$replacementCount = substr_count($source, $replacement);
// The patched block includes the original setTownId call.
if ($originalCount === 1 && $replacementCount === 1) {
    exit(0);
}
if ($originalCount !== 1 || $replacementCount !== 0) {
    throw new RuntimeException('Unexpected MyAAC starting-town implementation; review the Monk creation patch.');
}
if (file_put_contents($path, str_replace($original, $replacement, $source)) === false) {
    throw new RuntimeException('Could not patch MyAAC starting-town implementation.');
}
