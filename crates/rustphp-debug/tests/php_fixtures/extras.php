<?php
require __DIR__ . '/vendor/lib.php';

class Billing
{
    public function charge(int $amount): int
    {
        $total = vendor_double($amount);
        return $total + 1;
    }
}

class PaymentFailed extends RuntimeException {}

function risky()
{
    try {
        throw new PaymentFailed('declined');
    } catch (Exception $e) {
        return 'handled';
    }
}

$billing = new Billing();
$charged = $billing->charge(5);
$outcome = risky();
$spin = 0;
while (getenv('RUSTPHP_SPIN') && $spin < 50000000) {
    $spin++;
}
echo "charged=$charged outcome=$outcome\n";
