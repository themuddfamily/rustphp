<div class="greeting">
    {{ $user->name }}
    {!! $html !!}
    @if ($count > 0)
        <span>{{ $count }}</span>
    @endif
    {{-- a Blade comment --}}
</div>
