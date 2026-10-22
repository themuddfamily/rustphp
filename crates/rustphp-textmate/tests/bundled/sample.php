<!DOCTYPE html>
<html>
<head><title><?= htmlspecialchars($title) ?></title></head>
<body class="<?php echo $class; ?>">
<?php
declare(strict_types=1);

namespace App\Http;

// Greets the user.
function greet(string $name, int $count = 3): string
{
    $message = "Hello {$name}, you have $count messages";
    return $message . 'done';
}

final class Greeter
{
    public function __construct(private readonly array $names) {}
}
?>
<p>Inline HTML</p>
<script>const answer = 42;</script>
</body>
</html>
