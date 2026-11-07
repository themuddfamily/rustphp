<!DOCTYPE html>
<html>
<head><title><?= htmlspecialchars($title)?></title></head>
<body>
<?php if($items):?>
  <ul class="list">
  <?php foreach($items as $key=>$item):?>
    <li data-key="<?=$key?>"><?php echo $item['name'] ;?></li>
  <?php endforeach;?>
  </ul>
<?php elseif($empty): ?>
  <p>Nothing</p>
<?php else:?>
  <p><?php
  $message=sprintf('%d items',count($items));
  echo $message;
  ?></p>
<?php endif;?>
<script>
  var data = <?= json_encode($data,JSON_THROW_ON_ERROR) ?>;
</script>
<?php
function helper($a,$b){return $a+$b;}
$html=<<<HTML
  <div>{$title}</div>
  HTML;
?>
<footer><?php /* inline */ echo helper(1,2) ?></footer>
</body>
</html>
