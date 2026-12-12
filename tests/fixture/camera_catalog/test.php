<?php
// Run with PHP 8.3 CLI in an isolated network namespace. Only a loopback HTTP listener is used.
// The release pilot separately exercises MyAAC's real database and game admission.
if (PHP_SAPI !== 'cli') {
	exit(1);
}

const UNAVAILABLE = [
	'errorCode' => 3,
	'errorMessage' => 'The broadcast list is temporarily unavailable. Please try again later.',
];

function same($actual, $expected, string $case): void
{
	if ($actual !== $expected) {
		throw new RuntimeException("Failed: $case");
	}
}

function login(string $url, string $descriptor, string $field = 'accountname'): array
{
	$context = stream_context_create(['http' => [
		'method' => 'POST', 'header' => 'Content-Type: application/json', 'timeout' => 3,
		'content' => json_encode(['type' => 'login', $field => $descriptor, 'password' => 'sample']),
	]]);
	$body = file_get_contents($url, false, $context);
	return json_decode($body, true, 16, JSON_THROW_ON_ERROR);
}

function checkList(string $url, string $descriptor, array $expected, string $field = 'accountname'): void
{
	$response = login($url, $descriptor, $field);
	$characters = $response['playdata']['characters'];
	$world = $response['playdata']['worlds'][0];
	same([$world['id'], $world['name'], $world['externalportprotected']], [0, 'Test world', 7172], 'world');
	same(array_column($characters, 'name'), $expected, "$field $descriptor names");
	foreach ($characters as $index => $character) {
		same([$character['worldid'], $character['ismaincharacter']], [0, $index === 0], 'selection');
	}
	same($response['session']['sessionkey'], $descriptor . "\nsample", 'session');
}

function testCatalog(string $url, string $path): void
{
	foreach (['@cast', '@livestream'] as $descriptor) {
		same(login($url, $descriptor), UNAVAILABLE, 'missing file');
	}
	// Viewer discovery must never intercept the normal account path.
	same(login($url, 'ordinary-user'), ['route' => 'account'], 'ordinary login with missing catalog');
	$snapshot = [
		'version' => 1, 'generated_at' => time(), 'allowPlayerCast' => false,
		'bots' => [1, 2, 1], 'cast' => [3, 5, 6], 'livestream' => [4, 5, 6],
	];
	$live = ['Ada', 'Both', 'Live', 'Zed'];
	foreach ([false, true] as $enabled) {
		$snapshot['allowPlayerCast'] = $enabled;
		file_put_contents($path, json_encode($snapshot));
		foreach (['accountname', 'email'] as $field) {
			checkList($url, '@cast', $enabled ? ['Ada', 'Both', 'Cast', 'Zed'] : $live, $field);
			checkList($url, '@livestream', $live, $field);
		}
	}
	// If the clock ticks during a boundary request, repeat with a new timestamp.
	for ($attempt = 0; $attempt < 3; ++$attempt) {
		$now = time();
		file_put_contents($path, json_encode(['generated_at' => $now - 15] + $snapshot));
		$boundary = login($url, '@livestream');
		if (time() === $now) {
			break;
		}
	}
	same(array_column($boundary['playdata']['characters'], 'name'), $live, '15 seconds is still valid');
	// A new publication supersedes every SQL row and the previous snapshot.
	file_put_contents($path, json_encode(['bots' => [], 'cast' => [], 'livestream' => []] + $snapshot));
	checkList($url, '@cast', []);
	checkList($url, '@livestream', []);
	foreach ([
		['version' => 2], ['version' => '1'], ['generated_at' => time() + 60],
		['generated_at' => time() - 16], ['generated_at' => (string) time()],
		['allowPlayerCast' => 1], ['bots' => null], ['cast' => (object) []],
		['bots' => [0]], ['bots' => [-1]], ['cast' => ['3']], ['livestream' => [4294967296]],
	] as $invalid) {
		file_put_contents($path, json_encode($invalid + $snapshot));
		same(login($url, '@cast'), UNAVAILABLE, 'invalid ' . array_key_first($invalid));
	}
	foreach (['', '{', '{}', 'null', str_repeat(' ', 1048576) . json_encode($snapshot)] as $invalid) {
		file_put_contents($path, $invalid);
		same(login($url, '@livestream'), UNAVAILABLE, 'invalid file');
	}
}

$root = sys_get_temp_dir() . '/canary-camera-' . bin2hex(random_bytes(8));
$site = $root . '/site';
mkdir($site, 0700, true);
try {
	copy(__DIR__ . '/../../../deployment/web/login.php', $site . '/login.php');
	copy(__DIR__ . '/common.php', $site . '/common.php');
	// Stop at the first MyAAC dependency of the account branch, before authentication.
	file_put_contents("$site/functions.php", <<<'STUB'
<?php
function get_browser_real_ip() { exit(json_encode(['route' => 'account'])); }
STUB);
	foreach (['init', 'status'] as $include) {
		touch("$site/$include.php");
	}
	foreach ([true, false] as $wsl) {
		$socket = stream_socket_server('tcp://127.0.0.1:0');
		$address = stream_socket_get_name($socket, false);
		fclose($socket);
		$path = "$root/cameras.json";
		$server = proc_open(
			[PHP_BINARY, '-S', $address, '-t', $site],
			[2 => ['file', "$root/server.log", 'a']], $pipes, $site,
			$wsl ? ['CANARY_CAMERA_CATALOG' => $path] : []
		);
		try {
			for ($attempt = 0; $attempt < 100; ++$attempt) {
				$probe = @stream_socket_client("tcp://$address", $errno, $error, 0.1);
				if ($probe) {
					fclose($probe);
					break;
				}
				usleep(20000);
			}
			$url = "http://$address/login.php";
			if ($wsl) {
				testCatalog($url, $path);
			} else {
				checkList($url, '@cast', ['Closed SQL stream', 'Inactive SQL bot']);
			}
		} finally {
			proc_terminate($server);
			proc_close($server);
		}
	}
	echo "PASS camera catalog HTTP contract (S4)\n";
} finally {
	foreach (glob("$site/*") as $file) {
		unlink($file);
	}
	rmdir($site);
	foreach (glob("$root/*") as $file) {
		unlink($file);
	}
	rmdir($root);
}
