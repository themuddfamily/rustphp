<div  class = "{{ $type }}">
   Hello  {{ $name.'!' }} !
	Literal indentation stays here.
@if($active&&$ready)
<span  title = 'ok'>{{ strtoupper($name) }}</span>
@endif
@foreach($items as $item)
{{ $item->name }}
@endforeach
@php
$value=1+2;
@endphp
{{-- comment {{ untouched }} --}}
@verbatim
<div  class = "raw">{{ raw }}</div>
@endverbatim
</div>
