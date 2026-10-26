<?php
$orders = [new Order()];
$total = 4;
?>
<ul>
    <?php foreach ($orders as $order): ?>
        <li><?= $order->name ?></li>
    <?php endforeach; ?>
</ul>
<?php
function render(array $items): void {
    $local = 'hello';
    /* caret:inside */
}
/* caret:outside */
