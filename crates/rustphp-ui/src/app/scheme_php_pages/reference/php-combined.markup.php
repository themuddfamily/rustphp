<?php
$heredoc = <<< HEREDOC_ID
some $contents
HEREDOC_ID;

function foo() {
   <var>$a</var> = [0, 1, 2];
   return SomeClass::$shared;
}

// Sample comment

use AnotherClass as SomeAlias;
<attr>#[Attribute]</attr> class SomeClass extends One implements Another {
   <attr>#[Attribute</attr>(1, 2)<attr>]</attr> public $my;
   protected $myProtected;
   private $myPrivate;
   public static $shared;
   const CONSTANT = 0987654321;
   /**
    * Description by <a href="mailto:">user@host.dom</a>
    * Semantic highlighting:
    * Generated spectrum to pick colors for local variables and parameters:
    *  <rainbow_demo>Color#1</rainbow_demo> <rainbow_demo>SC1.1</rainbow_demo> <rainbow_demo>SC1.2</rainbow_demo> <rainbow_demo>SC1.3</rainbow_demo> <rainbow_demo>SC1.4</rainbow_demo> <rainbow_demo>Color#2</rainbow_demo> <rainbow_demo>SC2.1</rainbow_demo> <rainbow_demo>SC2.2</rainbow_demo> <rainbow_demo>SC2.3</rainbow_demo> <rainbow_demo>SC2.4</rainbow_demo> <rainbow_demo>Color#3</rainbow_demo>
    *  <rainbow_demo>Color#3</rainbow_demo> <rainbow_demo>SC3.1</rainbow_demo> <rainbow_demo>SC3.2</rainbow_demo> <rainbow_demo>SC3.3</rainbow_demo> <rainbow_demo>SC3.4</rainbow_demo> <rainbow_demo>Color#4</rainbow_demo> <rainbow_demo>SC4.1</rainbow_demo> <rainbow_demo>SC4.2</rainbow_demo> <rainbow_demo>SC4.3</rainbow_demo> <rainbow_demo>SC4.4</rainbow_demo> <rainbow_demo>Color#5</rainbow_demo>
    * @template <doctemplate>TValue</doctemplate>
    * @param <docparam>$abc</docparam>
    * @param <doctemplate>TValue</doctemplate> <docparam>$def</docparam>
    * @property <docproperty>$magic</docproperty>
    * <doccomment><doctagname>@method</doctagname></doccomment> <docmethod>m</docmethod>()
    * @return <docidentifier>SomeType</docidentifier>
    */
   function doSmth(<param>$abc</param>, <param>$def</param>, int $foo, SomeClass $bar) {
      /** @var <docidentifier>SomeAlias</docidentifier> <docvar>$b</docvar> */
      $b = new SomeAlias();
      foo();
      <param>$def</param> .=  self::magic;
      <param>$def</param> .=  self::CONSTANT;
      <var>$v</var> = Helper::convert(<na>namedArgument:</na> <param>$abc</param> . "\n {<param>$def</param>}" . $<param>$def</param>);
      <var>$q</var> = new Query( $this->invent(abs(0x80)) );
      <var>$q</var> = new Query( $this->protectedInvent(abs(0x80)) );
      <var>$q</var> = new Query( $this->privateInvent(abs(0x80)) );
      <var>$q</var> = $this->createQueryBuilder()
          ->where(<dql_expr><bg_str>"<identifier>p</identifier>.<instance_field>id</instance_field> <= <dql_placeholder>:id</dql_placeholder>"</bg_str></dql_expr>)
          ->setParameter(<bg_str>"<dql_placeholder>id</dql_placeholder>"</bg_str>, 1);
      return array(<var>$v</var> => <var>$q</var>->result);
   }
}

interface Another {
}

include (dirname(__FILE__) . "inc.php");
`rm -r`;

goto Label;

<p><bg><bg_tag><?php</bg_tag> <bg_pr>echo</bg_pr> <bg_str>"Hello, world!"</bg_str><bg_tag>?></bg_tag></bg></p>

Label:
№