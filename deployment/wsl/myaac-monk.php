<?php

$db = new PDO(
    'mysql:host=' . getenv('CANARY_DB_HOST') . ';dbname=' . getenv('CANARY_DB_NAME') . ';charset=utf8mb4',
    getenv('CANARY_DB_USER'), getenv('CANARY_DB_PASSWORD'),
    [PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION]
);

$db->beginTransaction();
try {
    $settings = $db->query("SELECT id, value FROM myaac_settings WHERE name = 'core' AND `key` = 'character_samples' FOR UPDATE")
        ->fetchAll(PDO::FETCH_ASSOC);
    if (count($settings) > 1) {
        throw new RuntimeException('Multiple MyAAC character_samples settings exist.');
    }

    $setting = $settings[0] ?? null;
    $samples = $setting['value'] ?? "1=Sorcerer Sample\n2=Druid Sample\n3=Paladin Sample\n4=Knight Sample";
    $monkSample = null;
    foreach (preg_split('/\r\n|\r|\n/', trim($samples)) as $line) {
        $parts = explode('=', trim($line));
        if ($parts[0] === '9') {
            $monkSample = $parts[1] ?? '';
        }
    }

    if ($monkSample === null || $monkSample === 'Monk Sample') {
        // The base image's fresh install has an administrator but can omit the sample characters.
        $sampleAccount = $db->query("SELECT account_id FROM players WHERE name = 'Knight Sample' AND vocation = 4")
            ->fetchColumn();
        if (!$sampleAccount) {
            $admin = $db->prepare('SELECT id FROM accounts WHERE name = ? AND type = 6');
            $admin->execute([getenv('MYAAC_ADMIN_ACCOUNT') ?: 'myaacadmin']);
            $sampleAccount = $admin->fetchColumn();
        }
        if (!$sampleAccount) {
            throw new RuntimeException('Could not identify the technical account for MyAAC Monk Sample.');
        }

        $sample = $db->query("SELECT account_id, vocation, town_id FROM players WHERE name = 'Monk Sample' FOR UPDATE")
            ->fetch(PDO::FETCH_ASSOC);
        if ($sample === false) {
            $insert = $db->prepare(<<<'SQL'
                INSERT INTO players (name, account_id, level, vocation, health, healthmax, experience,
                    lookbody, lookfeet, lookhead, looklegs, looktype, mana, manamax, soul, cap, town_id, sex, hide, conditions)
                VALUES ('Monk Sample', ?, 8, 9, 185, 185, 4200, 118, 114, 38, 57, 128, 35, 35, 100, 470, 2, 1, 1, '')
                SQL);
            $insert->execute([$sampleAccount]);
        } elseif ((int) $sample['account_id'] !== (int) $sampleAccount || (int) $sample['vocation'] !== 9) {
            throw new RuntimeException('MyAAC Monk Sample conflicts with an existing character.');
        } elseif ((int) $sample['town_id'] !== 2) {
            $update = $db->prepare("UPDATE players SET town_id = 2 WHERE name = 'Monk Sample' AND account_id = ?");
            $update->execute([$sampleAccount]);
        }
    } else {
        $existing = $db->prepare('SELECT 1 FROM players WHERE name = ? AND vocation = 9');
        $existing->execute([$monkSample]);
        if (!$existing->fetchColumn()) {
            throw new RuntimeException('The configured MyAAC Monk sample is missing or is not a Monk.');
        }
    }

    if ($monkSample === null) {
        $samples = rtrim($samples, "\r\n") . "\n9=Monk Sample";
        if ($setting === null) {
            $insert = $db->prepare("INSERT INTO myaac_settings (name, `key`, value) VALUES ('core', 'character_samples', ?)");
            $insert->execute([$samples]);
        } else {
            $update = $db->prepare('UPDATE myaac_settings SET value = ? WHERE id = ?');
            $update->execute([$samples, $setting['id']]);
        }
    }

    $db->commit();
} catch (Throwable $error) {
    $db->rollBack();
    throw $error;
}

echo "Monk character creation is ready.\n";
